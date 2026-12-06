import QuartzCore
import SwiftUI
import UIKit

private struct TouchEntry {
    var x: CGFloat
    var y: CGFloat
    let startX: CGFloat
    let startY: CGFloat
}

private enum LockedGestureMode {
    case pan
    case zoom
    case rotate
}

/// Captures 240Hz coalesced Apple Pencil pressure/tilt/hover + universal finger gestures.
final class PencilTouchView: UIView, UIPencilInteractionDelegate {
    weak var videoView: H264LayerView?

    var onPacket: ((PenPacket) -> Void)?
    var onPressurePreview: ((Double, Double) -> Void)?
    var onGestureFeedback: ((String?) -> Void)?

    var gestureProfile: UInt8 = 0 // 0=universal, 1=tablet, 2=keys
    var gestureSensitivity: Double = 1.0
    var pressureGamma: Double = 1.0
    var pressureDeadzone: Double = 0.02
    var tipTrailEnabled: Bool = true {
        didSet {
            if !tipTrailEnabled { clearTipTrail() }
        }
    }
    var allowTouchDraw: Bool = false
    var palmCooldownSec: TimeInterval = 0.10

    private var seq: UInt32 = 1
    private var currentTool: PenTool = .pen
    private var penActive = false
    private var lastPenSeenAt: CFTimeInterval = 0

    // Optional instant tip trail state
    private var lastTipPoint: CGPoint?
    private let trailContainerLayer = CALayer()

    // Multi-touch gesture state
    private var touchesMap: [ObjectIdentifier: TouchEntry] = [:]
    private var gestureStartAt: CFTimeInterval = 0
    private var maxTouches = 0
    private var moved = false
    private var singleFingerDragging = false
    private var longPressWorkItem: DispatchWorkItem?
    private var longPressFired = false
    private var lastTapAt: CFTimeInterval = 0
    private var lastTapPoint: CGPoint = .zero
    private var activeGesture = false
    private var lockedMode: LockedGestureMode?

    private var anchorMid: CGPoint?
    private var anchorDist: CGFloat?
    private var anchorAngle: CGFloat?
    private var prevMid: CGPoint?
    private var prevDist: CGFloat?
    private var prevAngle: CGFloat?

    override init(frame: CGRect) {
        super.init(frame: frame)
        isMultipleTouchEnabled = true
        backgroundColor = .clear

        trailContainerLayer.frame = bounds
        layer.addSublayer(trailContainerLayer)

        let hover = UIHoverGestureRecognizer(target: self, action: #selector(handlePencilHover(_:)))
        addGestureRecognizer(hover)

        let pencilInteraction = UIPencilInteraction()
        pencilInteraction.delegate = self
        addInteraction(pencilInteraction)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func layoutSubviews() {
        super.layoutSubviews()
        trailContainerLayer.frame = bounds
    }

    // MARK: - UIPencilInteractionDelegate

    func pencilInteractionDidTap(_ interaction: UIPencilInteraction) {
        currentTool = (currentTool == .pen) ? .eraser : .pen
        onGestureFeedback?(currentTool == .eraser ? "Eraser" : "Pen")
    }

    // MARK: - Apple Pencil Hover

    @objc private func handlePencilHover(_ recognizer: UIHoverGestureRecognizer) {
        guard !penActive else { return }
        let pt = recognizer.location(in: self)
        let (xn, yn) = mapPoint(pt)
        lastPenSeenAt = CACurrentMediaTime()

        switch recognizer.state {
        case .began, .changed:
            seq &+= 1
            onPacket?(PenPacket(
                kind: .penHover,
                tool: currentTool.rawValue,
                buttons: 0,
                flags: 0,
                xNorm: xn,
                yNorm: yn,
                pressure: 0,
                tiltX: 0,
                tiltY: 0,
                seq: seq
            ))
        case .ended, .cancelled:
            seq &+= 1
            onPacket?(PenPacket(
                kind: .penUp,
                tool: currentTool.rawValue,
                buttons: 0,
                flags: 0,
                xNorm: xn,
                yNorm: yn,
                pressure: 0,
                tiltX: 0,
                tiltY: 0,
                seq: seq
            ))
        default:
            break
        }
    }

    // MARK: - UITouch Handling

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        let now = CACurrentMediaTime()
        let pencilTouches = touches.filter { $0.type == .pencil }
        if !pencilTouches.isEmpty {
            penActive = true
            lastPenSeenAt = now
            cancelLongPress()
            forwardPencil(pencilTouches, event: event, kind: .penDown)
        }

        let directTouches = touches.filter { $0.type == .direct }
        if !directTouches.isEmpty {
            if allowTouchDraw && !isPalmBlocked(now: now, touchCount: 1) {
                forwardPencil(directTouches, event: event, kind: .penDown)
            } else {
                for t in directTouches {
                    handleDirectDown(t, now: now)
                }
            }
        }
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        let now = CACurrentMediaTime()
        let pencilTouches = touches.filter { $0.type == .pencil }
        if !pencilTouches.isEmpty {
            penActive = true
            lastPenSeenAt = now
            forwardPencil(pencilTouches, event: event, kind: .penMove)
        }

        let directTouches = touches.filter { $0.type == .direct }
        if !directTouches.isEmpty {
            if allowTouchDraw && !isPalmBlocked(now: now, touchCount: 1) {
                forwardPencil(directTouches, event: event, kind: .penMove)
            } else {
                for t in directTouches {
                    handleDirectMove(t, now: now)
                }
            }
        }
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        let now = CACurrentMediaTime()
        let pencilTouches = touches.filter { $0.type == .pencil }
        if !pencilTouches.isEmpty {
            penActive = false
            lastPenSeenAt = now
            lastTipPoint = nil
            onPressurePreview?(0, 0)
            forwardPencil(pencilTouches, event: event, kind: .penUp)
        }

        let directTouches = touches.filter { $0.type == .direct }
        if !directTouches.isEmpty {
            if allowTouchDraw && touchesMap.isEmpty {
                lastTipPoint = nil
                onPressurePreview?(0, 0)
                forwardPencil(directTouches, event: event, kind: .penUp)
            } else {
                for t in directTouches {
                    handleDirectUp(t, now: now)
                }
            }
        }
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        let now = CACurrentMediaTime()
        let pencilTouches = touches.filter { $0.type == .pencil }
        if !pencilTouches.isEmpty {
            penActive = false
            lastPenSeenAt = now
            lastTipPoint = nil
            onPressurePreview?(0, 0)
            forwardPencil(pencilTouches, event: event, kind: .penUp)
        }

        let directTouches = touches.filter { $0.type == .direct }
        if !directTouches.isEmpty {
            for t in directTouches {
                handleDirectCancel(t)
            }
        }
    }

    // MARK: - Pencil Forwarding & Instant Tip Trail

    private func applyPressureCurve(_ raw: Double) -> Float {
        let clamped = max(0.0, min(1.0, raw))
        let dz = max(0.0, min(0.4, pressureDeadzone))
        if clamped <= dz {
            return 0
        }
        let rescaled = (clamped - dz) / max(0.001, 1.0 - dz)
        let g = max(0.2, min(3.0, pressureGamma))
        let curved = pow(rescaled, g)
        return Float(max(0.001, min(1.0, curved)))
    }

    private func forwardPencil(_ touches: Set<UITouch>, event: UIEvent?, kind: PenInputKind) {
        for touch in touches {
            let samples = event?.coalescedTouches(for: touch) ?? [touch]
            for (idx, s) in samples.enumerated() {
                let pt = s.location(in: self)
                let (xn, yn) = mapPoint(pt)
                let maxForce = max(0.01, s.maximumPossibleForce)
                let rawForce: Double
                let pressure: Float
                if kind == .penUp {
                    rawForce = 0
                    pressure = 0
                } else if s.type == .pencil && s.maximumPossibleForce > 0 {
                    rawForce = min(1.0, Double(s.force / maxForce))
                    pressure = applyPressureCurve(rawForce)
                } else {
                    rawForce = 0.5
                    pressure = 0.5
                }
                let tiltDeg = s.type == .pencil
                    ? convertTilt(altitude: s.altitudeAngle, azimuth: s.azimuthAngle(in: self))
                    : (x: Int16(0), y: Int16(0))
                let k: PenInputKind = (idx == 0) ? kind : (kind == .penDown ? .penMove : kind)

                if idx == samples.count - 1 {
                    onPressurePreview?(rawForce, Double(pressure))
                }
                if tipTrailEnabled && (k == .penDown || k == .penMove) {
                    appendTipTrailSegment(to: pt, pressure: CGFloat(pressure), breakStroke: k == .penDown)
                } else if k == .penUp {
                    lastTipPoint = nil
                }

                seq &+= 1
                onPacket?(PenPacket(
                    kind: k,
                    tool: currentTool.rawValue,
                    buttons: k == .penUp ? 0 : 1,
                    flags: 0,
                    xNorm: xn,
                    yNorm: yn,
                    pressure: pressure,
                    tiltX: tiltDeg.x,
                    tiltY: tiltDeg.y,
                    seq: seq
                ))
            }
        }
    }

    private func appendTipTrailSegment(to point: CGPoint, pressure: CGFloat, breakStroke: Bool) {
        if breakStroke || lastTipPoint == nil {
            lastTipPoint = point
            return
        }
        guard let prev = lastTipPoint else { return }
        lastTipPoint = point

        let path = UIBezierPath()
        path.move(to: prev)
        path.addLine(to: point)

        let seg = CAShapeLayer()
        seg.path = path.cgPath
        seg.strokeColor = UIColor(red: 0.31, green: 0.55, blue: 1.0, alpha: 0.55).cgColor
        seg.lineWidth = 1.5 + pressure * 2.0
        seg.lineCap = .round
        seg.fillColor = nil
        seg.opacity = 0
        trailContainerLayer.addSublayer(seg)

        let anim = CABasicAnimation(keyPath: "opacity")
        anim.fromValue = 1.0
        anim.toValue = 0.0
        anim.duration = 0.16
        anim.fillMode = .forwards
        anim.isRemovedOnCompletion = false
        seg.add(anim, forKey: "fade")

        DispatchQueue.main.asyncAfter(deadline: .now() + 0.18) { [weak seg] in
            seg?.removeFromSuperlayer()
        }
    }

    private func clearTipTrail() {
        lastTipPoint = nil
        trailContainerLayer.sublayers?.forEach { $0.removeFromSuperlayer() }
    }

    // MARK: - Universal / Multi-Touch Gestures

    private func isPalmBlocked(now: CFTimeInterval = CACurrentMediaTime(), touchCount: Int = 1) -> Bool {
        if penActive && now - lastPenSeenAt > 1.5 {
            penActive = false
        }
        if touchCount >= 2 {
            return penActive
        }
        return penActive || (now - lastPenSeenAt < palmCooldownSec)
    }

    private func handleDirectDown(_ touch: UITouch, now: CFTimeInterval) {
        let nextCount = touchesMap.count + 1
        if isPalmBlocked(now: now, touchCount: nextCount) { return }

        let pt = touch.location(in: self)
        let key = ObjectIdentifier(touch)
        if touchesMap.isEmpty {
            gestureStartAt = now
            maxTouches = 0
            moved = false
            singleFingerDragging = false
            longPressFired = false
            activeGesture = false
            lockedMode = nil
        }

        touchesMap[key] = TouchEntry(x: pt.x, y: pt.y, startX: pt.x, startY: pt.y)
        maxTouches = max(maxTouches, touchesMap.count)

        if touchesMap.count == 1 && gestureProfile == 0 {
            scheduleLongPress(for: key)
        } else {
            cancelLongPress()
            singleFingerDragging = false
        }
        recomputeTwoFingerAnchor()
    }

    private func handleDirectMove(_ touch: UITouch, now: CFTimeInterval) {
        if isPalmBlocked(now: now, touchCount: touchesMap.count) {
            cancelLongPress()
            endActiveGesture()
            resetGestures()
            return
        }
        let key = ObjectIdentifier(touch)
        guard var entry = touchesMap[key] else { return }
        let pt = touch.location(in: self)
        entry.x = pt.x
        entry.y = pt.y
        touchesMap[key] = entry

        let distFromStart = hypot(pt.x - entry.startX, pt.y - entry.startY)

        if touchesMap.count == 1 && maxTouches == 1 {
            if gestureProfile == 0 {
                let threshold: CGFloat = (now - gestureStartAt < 0.06) ? 18 : 8
                if distFromStart > threshold && !longPressFired {
                    cancelLongPress()
                    moved = true
                    singleFingerDragging = true
                }
                if singleFingerDragging {
                    let (xn, yn) = mapPoint(pt)
                    emitGesture(.cursorMove, dx: 0, dy: 0, xNorm: xn, yNorm: yn)
                }
            } else if distFromStart > 14 {
                moved = true
            }
            return
        }

        if touchesMap.count == 2 {
            cancelLongPress()
            let pts = Array(touchesMap.values)
            let mid = CGPoint(x: (pts[0].x + pts[1].x) * 0.5, y: (pts[0].y + pts[1].y) * 0.5)
            let dxVec = pts[1].x - pts[0].x
            let dyVec = pts[1].y - pts[0].y
            let dist = hypot(dxVec, dyVec)
            let angle = atan2(dyVec, dxVec)

            if let pm = prevMid, let pd = prevDist, let pa = prevAngle {
                let dx = mid.x - pm.x
                let dy = mid.y - pm.y
                let dDist = dist - pd
                let dAngle = wrapAngle(angle - pa)

                if lockedMode == nil, let am = anchorMid, let ad = anchorDist, let aa = anchorAngle {
                    let cumPan = hypot(mid.x - am.x, mid.y - am.y)
                    let cumZoom = abs(dist - ad)
                    let cumRotArc = abs(wrapAngle(angle - aa)) * (max(dist, 40) * 0.5)

                    if cumRotArc > 12 && cumRotArc >= cumZoom * 1.1 && cumRotArc >= cumPan * 1.1 {
                        lockedMode = .rotate
                    } else if cumZoom > 12 && cumZoom >= cumPan * 1.05 && cumZoom >= cumRotArc * 1.05 {
                        lockedMode = .zoom
                    } else if cumPan > 24 || (cumPan > 12 && cumPan >= cumRotArc * 1.2 && cumPan >= cumZoom * 1.1) {
                        lockedMode = .pan
                    }
                }

                if let mode = lockedMode {
                    moved = true
                    activeGesture = true
                    let (mx, my) = mapPoint(mid)
                    let s = gestureSensitivity

                    switch mode {
                    case .rotate:
                        let mrad = Int16(clamping: Int((Double(dAngle) * 1000.0 * s).rounded()))
                        if mrad != 0 {
                            emitGesture(.rotate, dx: mrad, dy: 0, xNorm: mx, yNorm: my)
                            onGestureFeedback?("Rotate")
                            prevMid = mid; prevDist = dist; prevAngle = angle
                        }
                    case .zoom:
                        let dz = Int16(clamping: Int((Double(dDist) * s).rounded()))
                        if dz != 0 {
                            emitGesture(.zoom, dx: 0, dy: dz, xNorm: mx, yNorm: my)
                            onGestureFeedback?(dz >= 0 ? "Zoom +" : "Zoom -")
                            prevMid = mid; prevDist = dist; prevAngle = angle
                        }
                    case .pan:
                        let px = Int16(clamping: Int((Double(dx) * s).rounded()))
                        let py = Int16(clamping: Int((Double(dy) * s).rounded()))
                        if px != 0 || py != 0 {
                            emitGesture(.pan, dx: px, dy: py, xNorm: mx, yNorm: my)
                            onGestureFeedback?(gestureProfile == 0 ? "Scroll" : "Pan")
                            prevMid = mid; prevDist = dist; prevAngle = angle
                        }
                    }
                }
            } else {
                anchorMid = mid; anchorDist = dist; anchorAngle = angle
                prevMid = mid; prevDist = dist; prevAngle = angle
            }
            return
        }

        if distFromStart > 14 {
            moved = true
        }
    }

    private func handleDirectUp(_ touch: UITouch, now: CFTimeInterval) {
        let key = ObjectIdentifier(touch)
        guard let entry = touchesMap.removeValue(forKey: key) else { return }
        cancelLongPress()

        if touchesMap.count < 2 {
            endActiveGesture()
        }

        if touchesMap.isEmpty {
            let elapsed = now - gestureStartAt
            if !moved && !longPressFired && elapsed < 0.30 {
                if maxTouches == 1 && gestureProfile == 0 {
                    let pt = CGPoint(x: entry.x, y: entry.y)
                    let (xn, yn) = mapPoint(pt)
                    let isDouble = (now - lastTapAt < 0.30) && hypot(pt.x - lastTapPoint.x, pt.y - lastTapPoint.y) < 24
                    if isDouble {
                        lastTapAt = 0
                        emitGesture(.doubleClick, dx: 0, dy: 0, xNorm: xn, yNorm: yn)
                        onGestureFeedback?("Double Click")
                    } else {
                        lastTapAt = now
                        lastTapPoint = pt
                        emitGesture(.tapClick, dx: 0, dy: 0, xNorm: xn, yNorm: yn)
                        onGestureFeedback?("Click")
                    }
                } else if maxTouches == 2 {
                    emitGesture(.undo, dx: 0, dy: 0, xNorm: 0.5, yNorm: 0.5)
                    onGestureFeedback?("Undo")
                } else if maxTouches == 3 {
                    emitGesture(.redo, dx: 0, dy: 0, xNorm: 0.5, yNorm: 0.5)
                    onGestureFeedback?("Redo")
                }
            }
            resetGestures()
        } else {
            recomputeTwoFingerAnchor()
        }
    }

    private func handleDirectCancel(_ touch: UITouch) {
        let key = ObjectIdentifier(touch)
        guard touchesMap.removeValue(forKey: key) != nil else { return }
        cancelLongPress()
        if touchesMap.count < 2 {
            endActiveGesture()
        }
        if touchesMap.isEmpty {
            resetGestures()
        } else {
            recomputeTwoFingerAnchor()
        }
    }

    private func scheduleLongPress(for key: ObjectIdentifier) {
        cancelLongPress()
        let item = DispatchWorkItem { [weak self] in
            guard let self,
                  self.gestureProfile == 0,
                  self.touchesMap.count == 1,
                  self.maxTouches == 1,
                  !self.moved,
                  !self.longPressFired,
                  let entry = self.touchesMap[key] else { return }
            self.longPressFired = true
            self.moved = true
            let (xn, yn) = self.mapPoint(CGPoint(x: entry.x, y: entry.y))
            self.emitGesture(.rightClick, dx: 0, dy: 0, xNorm: xn, yNorm: yn)
            self.onGestureFeedback?("Right Click")
        }
        longPressWorkItem = item
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.45, execute: item)
    }

    private func cancelLongPress() {
        longPressWorkItem?.cancel()
        longPressWorkItem = nil
    }

    private func endActiveGesture() {
        lockedMode = nil
        if activeGesture {
            activeGesture = false
            emitGesture(.gestureEnd, dx: 0, dy: 0, xNorm: 0.5, yNorm: 0.5)
            onGestureFeedback?(nil)
        }
    }

    private func resetGestures() {
        cancelLongPress()
        touchesMap.removeAll()
        anchorMid = nil; anchorDist = nil; anchorAngle = nil
        prevMid = nil; prevDist = nil; prevAngle = nil
        maxTouches = 0
        moved = false
        singleFingerDragging = false
        longPressFired = false
        activeGesture = false
        lockedMode = nil
    }

    private func recomputeTwoFingerAnchor() {
        if touchesMap.count == 2 {
            let pts = Array(touchesMap.values)
            let mid = CGPoint(x: (pts[0].x + pts[1].x) * 0.5, y: (pts[0].y + pts[1].y) * 0.5)
            let dx = pts[1].x - pts[0].x
            let dy = pts[1].y - pts[0].y
            let dist = hypot(dx, dy)
            let angle = atan2(dy, dx)
            anchorMid = mid; anchorDist = dist; anchorAngle = angle
            prevMid = mid; prevDist = dist; prevAngle = angle
        } else {
            anchorMid = nil; anchorDist = nil; anchorAngle = nil
            prevMid = nil; prevDist = nil; prevAngle = nil
        }
    }

    // MARK: - Helpers

    private func mapPoint(_ pt: CGPoint) -> (Float, Float) {
        let vr = videoView?.videoRect ?? bounds
        let xn = Float(max(0, min(1, (pt.x - vr.minX) / max(1, vr.width))))
        let yn = Float(max(0, min(1, (pt.y - vr.minY) / max(1, vr.height))))
        return (xn, yn)
    }

    private func emitGesture(_ kind: PenGestureKind, dx: Int16, dy: Int16, xNorm: Float, yNorm: Float) {
        seq &+= 1
        onPacket?(PenPacket(
            kind: .gestureAction,
            tool: PenTool.pen.rawValue,
            buttons: gestureProfile,
            flags: kind.rawValue,
            xNorm: xNorm,
            yNorm: yNorm,
            pressure: 0,
            tiltX: dx,
            tiltY: dy,
            seq: seq
        ))
    }

    private func convertTilt(altitude: CGFloat, azimuth: CGFloat) -> (x: Int16, y: Int16) {
        let tiltMag = (.pi / 2.0 - altitude) * (180.0 / .pi)
        let tx = Int16(max(-90, min(90, Int((tiltMag * cos(azimuth)).rounded()))))
        let ty = Int16(max(-90, min(90, Int((tiltMag * sin(azimuth)).rounded()))))
        return (tx, ty)
    }

    private func wrapAngle(_ rad: CGFloat) -> CGFloat {
        var a = rad
        while a > .pi { a -= 2 * .pi }
        while a < -.pi { a += 2 * .pi }
        return a
    }
}

struct TabletStageRepresentable: UIViewRepresentable {
    @ObservedObject var usb: UsbBridgeServer
    var gestureProfile: UInt8
    var gestureSensitivity: Double
    var pressureGamma: Double
    var pressureDeadzone: Double
    var tipTrailEnabled: Bool
    var allowTouchDraw: Bool
    var palmCooldownMs: Double
    var onGestureFeedback: (String?) -> Void

    final class Coordinator {
        var videoView: H264LayerView?
        var touchView: PencilTouchView?
    }

    func makeCoordinator() -> Coordinator {
        Coordinator()
    }

    func makeUIView(context: Context) -> UIView {
        let container = UIView()
        container.backgroundColor = .black

        let videoView = H264LayerView()
        let touchView = PencilTouchView()
        touchView.videoView = videoView

        videoView.translatesAutoresizingMaskIntoConstraints = false
        touchView.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(videoView)
        container.addSubview(touchView)

        NSLayoutConstraint.activate([
            videoView.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            videoView.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            videoView.topAnchor.constraint(equalTo: container.topAnchor),
            videoView.bottomAnchor.constraint(equalTo: container.bottomAnchor),
            touchView.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            touchView.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            touchView.topAnchor.constraint(equalTo: container.topAnchor),
            touchView.bottomAnchor.constraint(equalTo: container.bottomAnchor),
        ])

        videoView.onFpsSample = { fps in
            usb.fps = fps
        }
        videoView.onStatus = { status in
            if usb.isConnected {
                usb.statusText = status
            }
        }
        usb.onVideoFrame = { data in
            videoView.enqueuePBV1(data)
        }
        usb.onResetVideo = {
            videoView.reset()
        }
        touchView.onPacket = { pkt in
            usb.send(pkt)
        }
        touchView.onPressurePreview = { raw, curved in
            usb.updatePressurePreview(raw: raw, curved: curved)
        }
        touchView.onGestureFeedback = onGestureFeedback

        context.coordinator.videoView = videoView
        context.coordinator.touchView = touchView
        return container
    }

    func updateUIView(_ uiView: UIView, context: Context) {
        guard let touchView = context.coordinator.touchView else { return }
        touchView.gestureProfile = gestureProfile
        touchView.gestureSensitivity = gestureSensitivity
        touchView.pressureGamma = pressureGamma
        touchView.pressureDeadzone = pressureDeadzone
        touchView.tipTrailEnabled = tipTrailEnabled
        touchView.allowTouchDraw = allowTouchDraw
        touchView.palmCooldownSec = max(0, palmCooldownMs / 1000.0)
        touchView.onGestureFeedback = onGestureFeedback
    }
}
