import SwiftUI

struct ContentView: View {
    @StateObject private var usb = UsbBridgeServer()
    @State private var showSidebar = true
    @State private var sidebarLeft = true
    @State private var showSettings = false
    @State private var gestureLabel: String?
    @State private var gestureClearWorkItem: DispatchWorkItem?

    @AppStorage("gestureProfile") private var gestureProfile: Int = 0
    @AppStorage("gestureSensitivity") private var gestureSensitivity: Double = 1.0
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
