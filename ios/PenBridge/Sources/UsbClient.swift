import Foundation
import Network
import QuartzCore

/// Listens on TCP port 9473 (`TCP_NODELAY`) for `usbmuxd` USB tunneling, with optional direct Wi-Fi TCP.
final class UsbBridgeServer: ObservableObject {
    @Published var isConnected = false
    @Published var statusText = "Waiting for USB (usbmuxd:9473)..."
    @Published var fps: Double = 0
    @Published var pressure: Double = 0

    var onVideoFrame: ((Data) -> Void)?
    var onResetVideo: (() -> Void)?

    private var listener: NWListener?
    private var activeConnection: NWConnection?
    private var rxBuffer = Data()
    private var lastPressureUiAt: CFTimeInterval = 0
    private let netQueue = DispatchQueue(label: "dev.penbridge.usb", qos: .userInteractive)

    func start() {
        startListener()
    }

    func startListener() {
        listener?.cancel()
        do {
            let tcpOptions = NWProtocolTCP.Options()
            tcpOptions.noDelay = true
            let params = NWParameters(tls: nil, tcp: tcpOptions)
            params.allowLocalEndpointReuse = true

            let listener = try NWListener(using: params, on: 9473)
            listener.stateUpdateHandler = { [weak self] state in
                DispatchQueue.main.async {
                    if case .failed(let err) = state {
                        self?.statusText = "USB listener error: \(err.localizedDescription)"
                    }
                }
            }
            listener.newConnectionHandler = { [weak self] conn in
                self?.accept(conn, label: "USB Connected")
            }
            listener.start(queue: netQueue)
            self.listener = listener
        } catch {
            DispatchQueue.main.async {
                self.statusText = "Failed to start USB listener: \(error.localizedDescription)"
            }
        }
    }

    func connectDirectTCP(host: String, port: UInt16 = 9473) {
        let trimmed = host.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let nwPort = NWEndpoint.Port(rawValue: port) else { return }
        let tcpOptions = NWProtocolTCP.Options()
        tcpOptions.noDelay = true
        let params = NWParameters(tls: nil, tcp: tcpOptions)
        let conn = NWConnection(host: NWEndpoint.Host(trimmed), port: nwPort, using: params)
        DispatchQueue.main.async {
            self.statusText = "Connecting to \(trimmed):\(port)..."
        }
        accept(conn, label: "TCP Connected (\(trimmed))")
    }

    func send(_ packet: PenPacket) {
        if packet.kind == .penDown || packet.kind == .penMove || packet.kind == .penUp {
            let p = packet.kind == .penUp ? 0.0 : Double(packet.pressure)
            let now = CACurrentMediaTime()
            if packet.kind == .penUp || now - lastPressureUiAt >= 0.033 {
                lastPressureUiAt = now
                DispatchQueue.main.async {
                    self.pressure = p
                }
            }
        }
        guard let conn = activeConnection else { return }
        conn.send(content: packet.encode(), completion: .contentProcessed { _ in })
    }

    func updatePressurePreview(_ value: Double) {
        let now = CACurrentMediaTime()
        if value == 0 || now - lastPressureUiAt >= 0.033 {
            lastPressureUiAt = now
            DispatchQueue.main.async {
                self.pressure = value
            }
        }
    }

    private func accept(_ conn: NWConnection, label: String) {
        activeConnection?.cancel()
        activeConnection = conn
        rxBuffer.removeAll(keepingCapacity: true)

        conn.stateUpdateHandler = { [weak self] state in
            DispatchQueue.main.async {
                guard let self else { return }
                switch state {
                case .ready:
                    self.isConnected = true
                    self.statusText = label
                case .cancelled, .failed:
                    if self.activeConnection === conn {
                        self.isConnected = false
                        self.fps = 0
                        self.pressure = 0
                        self.statusText = "Waiting for USB (usbmuxd:9473)..."
                        self.onResetVideo?()
                    }
                default:
                    break
                }
            }
        }
        conn.start(queue: netQueue)
        readLoop(conn)
    }

    private func readLoop(_ conn: NWConnection) {
        conn.receive(minimumIncompleteLength: 1, maximumLength: 65536) { [weak self] data, _, isComplete, error in
            guard let self else { return }
            if let data, !data.isEmpty {
                self.rxBuffer.append(data)
                self.drainFrames()
            }
            if error == nil && !isComplete {
                self.readLoop(conn)
            } else {
                DispatchQueue.main.async {
                    if self.activeConnection === conn {
                        self.isConnected = false
                        self.fps = 0
                        self.statusText = "Waiting for USB (usbmuxd:9473)..."
                        self.onResetVideo?()
                    }
                }
            }
        }
    }

    private func drainFrames() {
        while rxBuffer.count >= 4 {
            let s = rxBuffer.startIndex
            let frameLen = Int(
                UInt32(rxBuffer[s]) |
                (UInt32(rxBuffer[s + 1]) << 8) |
                (UInt32(rxBuffer[s + 2]) << 16) |
                (UInt32(rxBuffer[s + 3]) << 24)
            )
            guard frameLen > 16, frameLen < 16 * 1024 * 1024 else {
                rxBuffer.removeAll()
                return
            }
            guard rxBuffer.count >= 4 + frameLen else { return }
            let packet = Data(rxBuffer[(s + 4)..<(s + 4 + frameLen)])
            rxBuffer.removeFirst(4 + frameLen)
            onVideoFrame?(packet)
        }
    }
}
