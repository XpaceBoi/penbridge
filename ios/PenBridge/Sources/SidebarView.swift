import SwiftUI

struct ExpressKey: Identifiable {
    let id = UUID()
    let label: String
    let sub: String
    let keycode: UInt16
    let modMask: UInt8
    let isHold: Bool
}

struct SidebarView: View {
    let onFlipSide: () -> Void
    let onChord: (UInt16, UInt8, UInt8) -> Void
    @State private var latched: Set<UUID> = []

    private let keys: [ExpressKey] = [
        ExpressKey(label: "Undo", sub: "Ctrl+Z", keycode: 44, modMask: 1, isHold: false),
        ExpressKey(label: "Redo", sub: "Ctrl+Shift+Z", keycode: 44, modMask: 3, isHold: false),
        ExpressKey(label: "Brush", sub: "B", keycode: 48, modMask: 0, isHold: false),
        ExpressKey(label: "Eraser", sub: "E", keycode: 18, modMask: 0, isHold: false),
        ExpressKey(label: "Size -", sub: "[", keycode: 26, modMask: 0, isHold: false),
        ExpressKey(label: "Size +", sub: "]", keycode: 27, modMask: 0, isHold: false),
        ExpressKey(label: "Alt", sub: "Hold", keycode: 0, modMask: 4, isHold: true),
        ExpressKey(label: "Shift", sub: "Hold", keycode: 0, modMask: 2, isHold: true),
        ExpressKey(label: "Ctrl", sub: "Hold", keycode: 0, modMask: 1, isHold: true),
        ExpressKey(label: "Pan", sub: "Space", keycode: 57, modMask: 0, isHold: true),
    ]

    var body: some View {
        VStack(spacing: 6) {
            HStack {
                Text("KEYS")
                    .font(.system(size: 10, weight: .bold))
                    .foregroundColor(.secondary)
                Spacer()
                Button(action: onFlipSide) {
                    Text("⇄")
                        .font(.caption.bold())
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Color.white.opacity(0.08))
                        .cornerRadius(6)
                }
                .foregroundColor(.white)
            }
            .padding(.horizontal, 2)

            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 6) {
                    ForEach(keys) { k in
                        Button {
                            if k.isHold {
                                if latched.contains(k.id) {
                                    latched.remove(k.id)
                                    onChord(k.keycode, k.modMask, 2) // Up
                                } else {
                                    latched.insert(k.id)
                                    onChord(k.keycode, k.modMask, 1) // Down
                                }
                            } else {
                                onChord(k.keycode, k.modMask, 0) // Tap
                            }
                        } label: {
                            VStack(spacing: 1) {
                                Text(k.label)
                                    .font(.caption.bold())
                                Text(k.sub)
                                    .font(.system(size: 9))
                                    .foregroundColor(.secondary)
                            }
                            .frame(width: 82, height: 42)
                            .background(latched.contains(k.id) ? Color.blue.opacity(0.45) : Color.white.opacity(0.08))
                            .overlay(
                                RoundedRectangle(cornerRadius: 10)
                                    .stroke(latched.contains(k.id) ? Color.blue : Color.white.opacity(0.14), lineWidth: 1)
                            )
                            .foregroundColor(.white)
                            .cornerRadius(10)
                        }
                    }
                }
            }
        }
        .frame(width: 96)
        .frame(maxHeight: 540)
        .padding(8)
        .background(.ultraThinMaterial)
        .overlay(
            RoundedRectangle(cornerRadius: 16)
                .stroke(Color.white.opacity(0.14), lineWidth: 1)
        )
        .cornerRadius(16)
    }
}
