import Foundation

/// Which answers an opened notification offers.
public struct Reading: Equatable, Sendable {
    /// The request is held whole, and is shown.
    public private(set) var hasWhole = false
    /// The end of it has been on the screen.
    public private(set) var endSeen = false

    public init() {}

    public mutating func hold() { hasWhole = true }

    /// True the first time the end is on the screen.
    public mutating func look(at box: TextBox) -> Bool {
        guard hasWhole, !endSeen, box.showsEnd else { return false }
        endSeen = true
        return true
    }

    public var answers: [Choice] {
        (endSeen ? [.approve] : []) + (hasWhole ? [.reject] : [])
    }
}

/// Where the text stands in the part of its box that is on the screen. In
/// points.
public struct TextBox: Equatable, Sendable {
    /// How much of the text is above the box.
    public var top: Double
    /// The height of the box that is really on the screen: 0 while it is not.
    public var visible: Double
    /// The bottom of the last line, from the start of the text.
    public var end: Double

    public init(top: Double, visible: Double, end: Double) {
        self.top = top
        self.visible = visible
        self.end = end
    }

    public var showsEnd: Bool { visible > 0 && end > 0 && top + visible >= end - 1 }

    /// Where Next (`1`) or Back (`-1`) goes: a page less two lines, so that a
    /// line cut at the bottom of one page is whole on the next.
    public func page(_ way: Double, line: Double) -> Double {
        let step = max(line, visible - 2 * line)
        return min(max(0, top + way * step), max(0, end - visible))
    }
}

/// One line of the gateway's text. In that text only a label starts at the
/// left edge, so what the screen wraps must continue further in, or a long
/// value could pose as another label.
public struct TextLine: Equatable, Sendable {
    public let text: String
    /// How many columns in its wrapped part starts.
    public let hang: Int
}

public func lines(of text: String) -> [TextLine] {
    text.split(separator: "\n", omittingEmptySubsequences: false).map { (line: Substring) in
        TextLine(text: String(line), hang: min(line.prefix { $0 == " " }.count, 8) + 4)
    }
}

/// A piece of a line, for a screen whose text cannot be given a hanging
/// indent: `start` goes in a column as wide as `hang` characters, and `rest`
/// wraps beside it. So here too only a label starts at the left edge.
public struct TextRow: Equatable, Sendable {
    public let hang: Int
    public let start: String
    public let rest: String
}

/// A very long line comes in rows of `most` characters, because one piece of
/// text that is very tall can come out blank. The later ones start indented.
public func rows(of text: String, most: Int = 400) -> [TextRow] {
    lines(of: text).flatMap { line -> [TextRow] in
        var left = line.text.dropFirst(line.hang)
        var out = [TextRow(hang: line.hang, start: String(line.text.prefix(line.hang)), rest: String(left.prefix(most)))]
        left = left.dropFirst(most)
        while !left.isEmpty {
            out.append(TextRow(hang: line.hang, start: "", rest: String(left.prefix(most))))
            left = left.dropFirst(most)
        }
        return out
    }
}
