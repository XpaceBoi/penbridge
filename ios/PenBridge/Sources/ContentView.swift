import SwiftUI

private struct PressureCurveGraph: View {
    let gamma: Double
    let deadzone: Double
    let liveRawPressure: Double

    private func evaluate(_ raw: Double) -> Double {
        let clamped = max(0.0, min(1.0, raw))
        let dz = max(0.0, min(0.4, deadzone))
        if clamped <= dz { return 0.0 }
        let rescaled = (clamped - dz) / max(0.001, 1.0 - dz)
        return max(0.0, min(1.0, pow(rescaled, max(0.2, min(3.0, gamma)))))
    }

    var body: some View {
        GeometryReader { geo in
            let w = geo.size.width
            let h = geo.size.height
            ZStack {
                RoundedRectangle(cornerRadius: 10)
                    .fill(Color(red: 0.05, green: 0.07, blue: 0.11))

                // Subtle 4x4 grid
                Path { p in
                    for i in 1..<4 {
                        let fx = w * CGFloat(i) / 4.0
                        let fy = h * CGFloat(i) / 4.0
                        p.move(to: CGPoint(x: fx, y: 0))
                        p.addLine(to: CGPoint(x: fx, y: h))
                        p.move(to: CGPoint(x: 0, y: fy))
                        p.addLine(to: CGPoint(x: w, y: fy))
                    }
                }
                .stroke(Color.white.opacity(0.08), lineWidth: 1)

                // Linear reference diagonal
                Path { p in
                    p.move(to: CGPoint(x: 0, y: h))
                    p.addLine(to: CGPoint(x: w, y: 0))
                }
                .stroke(Color.white.opacity(0.2), style: StrokeStyle(lineWidth: 1, dash: [4, 4]))

                // Active pressure curve
                Path { p in
                    let steps = 48
                    for i in 0...steps {
                        let xNorm = Double(i) / Double(steps)
                        let yNorm = evaluate(xNorm)
                        let pt = CGPoint(x: CGFloat(xNorm) * w, y: (1.0 - CGFloat(yNorm)) * h)
                        if i == 0 {
                            p.move(to: pt)
                        } else {
                            p.addLine(to: pt)
                        }
                    }
                }
                .stroke(
                    LinearGradient(colors: [.blue, .teal], startPoint: .bottomLeading, endPoint: .topTrailing),
                    style: StrokeStyle(lineWidth: 2.5, lineCap: .round, lineJoin: .round)
                )

                // Live Apple Pencil dot
                if liveRawPressure > 0 {
                    let out = evaluate(liveRawPressure)
                    Circle()
                        .fill(Color.teal)
                        .frame(width: 9, height: 9)
                        .position(
                            x: CGFloat(liveRawPressure) * w,
                            y: (1.0 - CGFloat(out)) * h
                        )
                }
            }
            .overlay(
                RoundedRectangle(cornerRadius: 10)
                    .stroke(Color.white.opacity(0.14), lineWidth: 1)
            )
        }
        .frame(height: 120)
    }
}

struct ContentView: View {
    @StateObject private var usb = UsbBridgeServer()
    @State private var showSidebar = true
    @State private var sidebarLeft = true
    @State private var showSettings = false
    @State private var gestureLabel: String?
    @State private var gestureClearWorkItem: DispatchWorkItem?

    @AppStorage("gestureProfile") private var gestureProfile: Int = 0
    @AppStorage("gestureSensitivity") private var gestureSensitivity: Double = 1.0
    @AppStorage("pressureGamma") private var pressureGamma: Double = 1.0
    @AppStorage("pressureDeadzone") private var pressureDeadzone: Double = 0.02
    @AppStorage("tipTrailEnabled") private var tipTrailEnabled: Bool = true
    @AppStorage("allowTouchDraw") private var allowTouchDraw: Bool = false
    @AppStorage("palmCooldownMs") private var palmCooldownMs: Double = 100
    @AppStorage("directTcpHost") private var directTcpHost: String = ""

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()

            TabletStageRepresentable(
                usb: usb,
                gestureProfile: UInt8(clamping: gestureProfile),
                gestureSensitivity: gestureSensitivity,
                pressureGamma: pressureGamma,
                pressureDeadzone: pressureDeadzone,
                tipTrailEnabled: tipTrailEnabled,
                allowTouchDraw: allowTouchDraw,
                palmCooldownMs: palmCooldownMs,
                onGestureFeedback: showGestureFeedback
            )
            .ignoresSafeArea()

            VStack {
                HStack(spacing: 10) {
                    Circle()
                        .fill(usb.isConnected ? Color.green : Color.orange)
                        .frame(width: 8, height: 8)
                    Text(gestureLabel ?? usb.statusText)
                        .font(.caption.weight(.medium))
                        .lineLimit(1)
                    Text(usb.fps > 0 ? "\(Int(usb.fps.rounded())) fps" : "-- fps")
                        .font(.caption.monospacedDigit())
                        .foregroundColor(.secondary)

                    ZStack(alignment: .leading) {
                        Capsule()
                            .fill(Color.white.opacity(0.14))
                            .frame(width: 44, height: 6)
                        Capsule()
                            .fill(LinearGradient(colors: [.blue, .teal], startPoint: .leading, endPoint: .trailing))
                            .frame(width: max(0, min(44, CGFloat(usb.pressure) * 44)), height: 6)
                    }

                    Button("Keys") { showSidebar.toggle() }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                    Button("⚙") { showSettings = true }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(.ultraThinMaterial)
                .overlay(
                    Capsule()
                        .stroke(Color.white.opacity(0.14), lineWidth: 1)
                )
                .clipShape(Capsule())
                .padding(.top, 8)
                Spacer()
            }

            if showSidebar {
                HStack {
                    if !sidebarLeft { Spacer() }
                    SidebarView(
                        onFlipSide: { sidebarLeft.toggle() },
                        onChord: { keycode, modMask, action in
                            usb.send(PenPacket(
                                kind: .keyChord,
                                flags: action,
                                xNorm: Float(keycode),
                                yNorm: Float(modMask)
                            ))
                        }
                    )
                    .padding(.horizontal, 12)
                    if sidebarLeft { Spacer() }
                }
            }
        }
        .onAppear { usb.start() }
        .statusBarHidden(true)
        .sheet(isPresented: $showSettings) {
            NavigationStack {
                Form {
                    Section("Apple Pencil Pressure Curve") {
                        PressureCurveGraph(
                            gamma: pressureGamma,
                            deadzone: pressureDeadzone,
                            liveRawPressure: usb.rawPressure
                        )
                        .padding(.vertical, 4)

                        HStack(spacing: 8) {
                            presetButton("Soft", gamma: 0.65, deadzone: 0.01)
                            presetButton("Linear", gamma: 1.0, deadzone: 0.02)
                            presetButton("Firm", gamma: 1.6, deadzone: 0.05)
                        }

                        VStack(alignment: .leading) {
                            Text("Gamma: \(String(format: "%.2f", pressureGamma))")
                            Slider(value: $pressureGamma, in: 0.3...2.5, step: 0.05)
                        }

                        VStack(alignment: .leading) {
                            Text("Deadzone: \(String(format: "%.2f", pressureDeadzone))")
                            Slider(value: $pressureDeadzone, in: 0.0...0.25, step: 0.01)
                        }
                    }

                    Section("Touch Gestures") {
                        Picker("Touch Gesture Mode", selection: $gestureProfile) {
                            Text("Desktop / All Apps (Tap, Scroll, Zoom)").tag(0)
                            Text("Tablet Canvas (Krita Space+Drag)").tag(1)
                            Text("Shortcut Keys (+/- & 4/6)").tag(2)
                        }
                        VStack(alignment: .leading) {
                            Text("Gesture Speed: \(String(format: "%.2f×", gestureSensitivity))")
                            Slider(value: $gestureSensitivity, in: 0.3...2.0, step: 0.05)
                        }
                    }

                    Section("Apple Pencil & Touch") {
                        Toggle("Instant Tip Trail (Low-Latency Preview)", isOn: $tipTrailEnabled)
                        Toggle("Allow Finger Drawing (without Pencil)", isOn: $allowTouchDraw)
                        VStack(alignment: .leading) {
                            Text("Palm Rejection Cooldown: \(Int(palmCooldownMs)) ms")
                            Slider(value: $palmCooldownMs, in: 0...500, step: 25)
                        }
                    }

                    Section("USB & Direct TCP") {
                        Text(usb.statusText)
                            .font(.footnote)
                            .foregroundColor(.secondary)
                        TextField("Optional Direct Wi-Fi Host (e.g. 192.168.1.50)", text: $directTcpHost)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled(true)
                        HStack {
                            Button("Connect TCP :9473") {
                                usb.connectDirectTCP(host: directTcpHost)
                            }
                            .disabled(directTcpHost.trimmingCharacters(in: .whitespaces).isEmpty)
                            Spacer()
                            Button("Reset USB Listener") {
                                usb.startListener()
                            }
                        }
                        Text("For USB cable mode, plug into Linux with `usbmuxd` running and start `penbridge-daemon`.")
                            .font(.caption)
                            .foregroundColor(.secondary)
                    }
                }
                .navigationTitle("PenBridge Settings")
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Done") { showSettings = false }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func presetButton(_ title: String, gamma: Double, deadzone: Double) -> some View {
        let isSelected = abs(pressureGamma - gamma) < 0.02 && abs(pressureDeadzone - deadzone) < 0.005
        Button(title) {
            pressureGamma = gamma
            pressureDeadzone = deadzone
        }
        .buttonStyle(.bordered)
        .tint(isSelected ? .teal : .secondary)
    }

    private func showGestureFeedback(_ label: String?) {
        gestureClearWorkItem?.cancel()
        if let label {
            gestureLabel = "Gesture: \(label)"
            let item = DispatchWorkItem {
                gestureLabel = nil
            }
            gestureClearWorkItem = item
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.9, execute: item)
        } else {
            let item = DispatchWorkItem {
                gestureLabel = nil
            }
            gestureClearWorkItem = item
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.4, execute: item)
        }
    }
}

@main
struct PenBridgeApp: App {
    var body: some Scene {
        WindowGroup {
            ContentView()
        }
    }
}
