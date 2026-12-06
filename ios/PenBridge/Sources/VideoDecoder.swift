import AVFoundation
import CoreMedia
import Foundation
import QuartzCore
import UIKit

/// Hardware-accelerated Annex-B H.264 decoder rendered via `AVSampleBufferDisplayLayer`
/// with bounded queue depth and automatic IDR flush on backlog.
final class H264LayerView: UIView {
    override class var layerClass: AnyClass { AVSampleBufferDisplayLayer.self }
    var displayLayer: AVSampleBufferDisplayLayer { layer as! AVSampleBufferDisplayLayer }

    var onFpsSample: ((Double) -> Void)?
    var onStatus: ((String) -> Void)?

    // Main-thread-only video dimensions so `videoRect` is race-free with UIKit touch mapping.
    private(set) var videoSize = CGSize(width: 1920, height: 1080)

    var videoRect: CGRect {
        guard bounds.width > 0, bounds.height > 0, videoSize.width > 0, videoSize.height > 0 else {
            return bounds
        }
        return AVMakeRect(aspectRatio: videoSize, insideRect: bounds)
    }

    // Backlog guard shared between `netQueue`, `decodeQueue`, and `main`.
    private let queueLock = NSLock()
    private var pendingFrames = 0
    private var dropUntilIdr = false
    private var layerReadySnapshot = true

    // Serialized exclusively on `decodeQueue`
    private let decodeQueue = DispatchQueue(label: "dev.penbridge.h264decode", qos: .userInteractive)
    private var formatDesc: CMVideoFormatDescription?
    private var sps: Data?
    private var pps: Data?
    private var hasKeyframe = false
    private var decodedSize = CGSize(width: 1920, height: 1080)

    // Main-thread-only presentation/FPS state
    private var hasRenderedFrame = false
    private var frameCount = 0
    private var lastFpsAt = CACurrentMediaTime()

    override init(frame: CGRect) {
        super.init(frame: frame)
        displayLayer.videoGravity = .resizeAspect
        displayLayer.backgroundColor = UIColor(red: 0.043, green: 0.051, blue: 0.071, alpha: 1.0).cgColor
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func reset() {
        queueLock.lock()
        pendingFrames = 0
        dropUntilIdr = false
        layerReadySnapshot = true
        queueLock.unlock()

        decodeQueue.async { [weak self] in
            guard let self else { return }
            self.hasKeyframe = false
            self.sps = nil
            self.pps = nil
            self.formatDesc = nil
            self.decodedSize = CGSize(width: 1920, height: 1080)
        }
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.hasRenderedFrame = false
            self.frameCount = 0
            self.lastFpsAt = CACurrentMediaTime()
            self.videoSize = CGSize(width: 1920, height: 1080)
            self.displayLayer.flushAndRemoveImage()
            self.onFpsSample?(0)
        }
    }

    /// Consumes a `PBV1` packet (16-byte header + Annex-B H.264 access unit).
    func enqueuePBV1(_ packet: Data) {
        guard packet.count > 16 else { return }
        let s = packet.startIndex
        guard packet[s] == 0x50, packet[s + 1] == 0x42, packet[s + 2] == 0x56, packet[s + 3] == 0x31 else { return }
        let isIdr = (packet[s + 4] == 1)

        queueLock.lock()
        let depth = pendingFrames
        let layerReady = layerReadySnapshot
        if !isIdr && (dropUntilIdr || depth > 2 || !layerReady) {
            dropUntilIdr = true
            queueLock.unlock()
            return
        }
        if isIdr {
            dropUntilIdr = false
        }
        let flushBeforeEnqueue = isIdr && (depth > 1 || !layerReady)
        pendingFrames = depth + 1
        queueLock.unlock()

        decodeQueue.async { [weak self] in
            guard let self else { return }
            defer {
                self.queueLock.lock()
                self.pendingFrames = max(0, self.pendingFrames - 1)
                self.queueLock.unlock()
            }
            self.processPBV1(packet, isIdr: isIdr, flushBeforeEnqueue: flushBeforeEnqueue)
        }
    }

    private func processPBV1(_ packet: Data, isIdr: Bool, flushBeforeEnqueue: Bool) {
        if !isIdr {
            queueLock.lock()
            let skip = dropUntilIdr
            queueLock.unlock()
            if skip { return }
        }

        let s = packet.startIndex
        let hdrW = UInt16(packet[s + 6]) | (UInt16(packet[s + 7]) << 8)
        let hdrH = UInt16(packet[s + 8]) | (UInt16(packet[s + 9]) << 8)
        if hdrW > 0, hdrH > 0 {
            decodedSize = CGSize(width: CGFloat(hdrW), height: CGFloat(hdrH))
        }

        let payload = Data(packet[(s + 16)..<packet.endIndex])
        let nals = splitAnnexBNals(payload)

        var avccData = Data()
        var sawIdr = isIdr
        var paramsUpdated = false

        for nal in nals {
            guard let first = nal.first else { continue }
            let nalType = first & 0x1F
            if nalType == 7 {
                if sps != nal {
                    sps = nal
                    paramsUpdated = true
                }
            } else if nalType == 8 {
                if pps != nal {
                    pps = nal
                    paramsUpdated = true
                }
            } else if nalType == 1 || nalType == 5 {
                if nalType == 5 { sawIdr = true }
                var lenBE = UInt32(nal.count).bigEndian
                withUnsafeBytes(of: &lenBE) { avccData.append(contentsOf: $0) }
                avccData.append(nal)
            }
        }

        if paramsUpdated {
            rebuildFormatDescIfReady()
        }

        if !hasKeyframe {
            guard sawIdr, formatDesc != nil else { return }
            hasKeyframe = true
        }

        guard let formatDesc, !avccData.isEmpty else { return }

        var blockBuf: CMBlockBuffer?
        let status = CMBlockBufferCreateWithMemoryBlock(
            allocator: kCFAllocatorDefault,
            memoryBlock: nil,
            blockLength: avccData.count,
            blockAllocator: kCFAllocatorDefault,
            customBlockSource: nil,
            offsetToData: 0,
            dataLength: avccData.count,
            flags: 0,
            blockBufferOut: &blockBuf
        )
        guard status == kCMBlockBufferNoErr, let blockBuf else { return }

        let copyStatus = avccData.withUnsafeBytes { raw -> OSStatus in
            guard let base = raw.baseAddress else { return -1 }
            return CMBlockBufferReplaceDataBytes(
                with: base,
                blockBuffer: blockBuf,
                offsetIntoDestination: 0,
                dataLength: avccData.count
            )
        }
        guard copyStatus == kCMBlockBufferNoErr else { return }

        var sampleBuf: CMSampleBuffer?
        var sampleSize = avccData.count
        CMSampleBufferCreateReady(
            allocator: kCFAllocatorDefault,
            dataBuffer: blockBuf,
            formatDescription: formatDesc,
            sampleCount: 1,
            sampleTimingEntryCount: 0,
            sampleTimingArray: nil,
            sampleSizeEntryCount: 1,
            sampleSizeArray: &sampleSize,
            sampleBufferOut: &sampleBuf
        )

        guard let sampleBuf else { return }
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuf, createIfNecessary: true),
           CFArrayGetCount(attachments) > 0,
           let rawDict = CFArrayGetValueAtIndex(attachments, 0) {
            let dict = unsafeBitCast(rawDict, to: CFMutableDictionary.self)
            CFDictionarySetValue(
                dict,
                Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                Unmanaged.passUnretained(kCFBooleanTrue).toOpaque()
            )
        }

        let targetSize = decodedSize
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            if self.videoSize != targetSize {
                self.videoSize = targetSize
            }

            let layerBroken = self.displayLayer.status == .failed || self.displayLayer.requiresFlushToResumeDecoding
            let needsFlush = layerBroken || flushBeforeEnqueue || !self.displayLayer.isReadyForMoreMediaData

            if sawIdr {
                if needsFlush {
                    self.displayLayer.flush()
                }
            } else if needsFlush {
                self.displayLayer.flush()
                self.queueLock.lock()
                self.dropUntilIdr = true
                self.layerReadySnapshot = true
                self.queueLock.unlock()
                self.decodeQueue.async {
                    self.hasKeyframe = false
                }
                self.onStatus?("Catching up to keyframe...")
                return
            }

            self.displayLayer.enqueue(sampleBuf)

            let readyAfter = self.displayLayer.isReadyForMoreMediaData
                && self.displayLayer.status != .failed
                && !self.displayLayer.requiresFlushToResumeDecoding
            self.queueLock.lock()
            self.layerReadySnapshot = readyAfter
            self.queueLock.unlock()

            if !self.hasRenderedFrame {
                self.hasRenderedFrame = true
                self.onStatus?("USB Streaming \(Int(targetSize.width))×\(Int(targetSize.height))")
            }

            self.frameCount += 1
            let now = CACurrentMediaTime()
            let elapsed = now - self.lastFpsAt
            if elapsed >= 1.0 {
                let sampleFps = Double(self.frameCount) / elapsed
                self.frameCount = 0
                self.lastFpsAt = now
                self.onFpsSample?(sampleFps)
            }
        }
    }

    private func rebuildFormatDescIfReady() {
        guard let sps, let pps else { return }
        var newDesc: CMVideoFormatDescription?
        let status = sps.withUnsafeBytes { spsPtr -> OSStatus in
            pps.withUnsafeBytes { ppsPtr -> OSStatus in
                guard let spsBase = spsPtr.bindMemory(to: UInt8.self).baseAddress,
                      let ppsBase = ppsPtr.bindMemory(to: UInt8.self).baseAddress else {
                    return -1
                }
                let ptrs: [UnsafePointer<UInt8>] = [spsBase, ppsBase]
                let sizes = [sps.count, pps.count]
                return CMVideoFormatDescriptionCreateFromH264ParameterSets(
                    allocator: kCFAllocatorDefault,
                    parameterSetCount: 2,
                    parameterSetPointers: ptrs,
                    parameterSetSizes: sizes,
                    nalUnitHeaderLength: 4,
                    formatDescriptionOut: &newDesc
                )
            }
        }
        if status == 0, let newDesc {
            formatDesc = newDesc
            let dims = CMVideoFormatDescriptionGetDimensions(newDesc)
            if dims.width > 0, dims.height > 0 {
                decodedSize = CGSize(width: CGFloat(dims.width), height: CGFloat(dims.height))
            }
        }
    }

    private func splitAnnexBNals(_ data: Data) -> [Data] {
        var result: [Data] = []
        var i = 0
        var nalStart: Int?
        while i + 3 <= data.count {
            let is4 = i + 4 <= data.count && data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 0 && data[i + 3] == 1
            let is3 = data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1
            if is4 || is3 {
                if let start = nalStart {
                    result.append(data.subdata(in: start..<i))
                }
                nalStart = i + (is4 ? 4 : 3)
                i = nalStart!
                continue
            }
            i += 1
        }
        if let start = nalStart, start < data.count {
            result.append(data.subdata(in: start..<data.count))
        }
        return result
    }
}
