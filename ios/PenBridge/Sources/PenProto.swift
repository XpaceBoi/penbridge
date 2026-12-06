import Foundation

enum PenInputKind: UInt8 {
    case penMove = 1
    case penDown = 2
    case penUp = 3
    case penHover = 4
    case keyChord = 5
    case gestureAction = 6
}

enum PenTool: UInt8 {
    case pen = 0
    case eraser = 1
}

enum PenGestureKind: UInt8 {
    case zoom = 1
    case pan = 2
    case undo = 3
    case redo = 4
    case rotate = 5
    case gestureEnd = 6
    case tapClick = 7
    case doubleClick = 8
    case rightClick = 9
    case cursorMove = 10
}

struct PenPacket {
    var kind: PenInputKind
    var tool: UInt8 = PenTool.pen.rawValue
    var buttons: UInt8 = 0
    var flags: UInt8 = 0
    var xNorm: Float = 0
    var yNorm: Float = 0
    var pressure: Float = 0
    var tiltX: Int16 = 0
    var tiltY: Int16 = 0
    var seq: UInt32 = 0

    func encode() -> Data {
        var data = Data(count: 24)
        data[0] = kind.rawValue
        data[1] = tool
        data[2] = buttons
        data[3] = flags
        withUnsafeBytes(of: xNorm.bitPattern.littleEndian) { data.replaceSubrange(4..<8, with: $0) }
        withUnsafeBytes(of: yNorm.bitPattern.littleEndian) { data.replaceSubrange(8..<12, with: $0) }
        withUnsafeBytes(of: pressure.bitPattern.littleEndian) { data.replaceSubrange(12..<16, with: $0) }
        withUnsafeBytes(of: tiltX.littleEndian) { data.replaceSubrange(16..<18, with: $0) }
        withUnsafeBytes(of: tiltY.littleEndian) { data.replaceSubrange(18..<20, with: $0) }
        withUnsafeBytes(of: seq.littleEndian) { data.replaceSubrange(20..<24, with: $0) }
        return data
    }
}
