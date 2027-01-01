import Foundation
import XCTest
@testable import PhoneAnswers

final class ShowingTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_798_800_000)

    func testEveryKindArrivesWholeInTheNotification() throws {
        for (kind, text) in kinds {
            let r = try whole(text)
            let s = try Shown(r, now: now)
            XCTAssertEqual(s.title, r.title, kind)
            XCTAssertTrue(s.body.hasPrefix(text), kind)
            let c = try XCTUnwrap(Carried(userInfo: s.added), kind)
            XCTAssertEqual(c.whole, r, kind)
            XCTAssertTrue(c.matches(r), kind)
            XCTAssertNil(c.again, kind)
        }
    }

    func testALongTextIsLeftOutAndItsLengthIsInBytes() throws {
        let fits = try whole(String(repeating: "é", count: inlineText / 2))
        XCTAssertNotNil(Carried(fits).whole)
        let long = try whole(String(repeating: "é", count: inlineText / 2) + "x")
        let c = try XCTUnwrap(Carried(userInfo: try Shown(long, now: now).added))
        XCTAssertNil(c.whole)
        XCTAssertTrue(c.matches(long), "the view fetches it, and checks it is this one")
        XCTAssertFalse(c.matches(fits))
    }

    func testATextThatIsNotTheOneNamedIsNotWhole() throws {
        var added = try Shown(try whole("rm a"), now: now).added
        added = added.mapValues { $0.replacingOccurrences(of: "rm a", with: "rm b") }
        XCTAssertNil(try XCTUnwrap(Carried(userInfo: added)).whole)
        XCTAssertNil(Carried(userInfo: [:]))
        XCTAssertNil(Carried(userInfo: [Carried.key: "{"]))
    }

    func testTheClosedNotificationSaysWhatItLeavesOut() throws {
        XCTAssertEqual(opening(of: "short"), "short")
        let cut = opening(of: String(repeating: "a", count: 1_001))
        XCTAssertTrue(cut.hasPrefix(String(repeating: "a", count: 1_000) + "…"))
        XCTAssertTrue(cut.hasSuffix("This is only the start. Open it to see all of it."))
    }

    /// A request that did not change is not said to have changed.
    func testARequestShownAgainSaysWhy() throws {
        for why in Again.allCases {
            let s = try Shown(try whole("npm test"), again: why, now: now)
            XCTAssertTrue(s.body.hasPrefix(why.words + "\n\nnpm test"))
            XCTAssertEqual(Carried(userInfo: s.added)?.again, why)
            XCTAssertTrue(why.words.contains("Nothing was decided."))
            XCTAssertEqual(why.words.contains("changed"), why == .changed)
        }
        XCTAssertEqual(AnswerResult.allCases.filter { $0.again != nil }, [.changed, .unmatched])
    }

    func testEveryProblemHasItsWords() {
        for why in NoRequest.allCases {
            XCTAssertEqual(Shown.problem(in: Shown.problem(why)), why)
            XCTAssertFalse(why.words.isEmpty)
            XCTAssertFalse(why.watchWords.contains("Review"), "the Watch has no such button")
        }
        XCTAssertNil(Shown.problem(in: [:]))
    }

    func testWhenItExpiresInThePhonesOwnTimeZone() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(identifier: "Europe/Dublin"))
        let locale = Locale(identifier: "en_GB")
        let noon = try XCTUnwrap(calendar.date(from: DateComponents(year: 2027, month: 1, day: 2, hour: 12)))
        func at(_ seconds: Double, counting: Bool = true) -> String {
            expiry((noon.timeIntervalSince1970 + seconds) * 1000, now: noon, counting: counting,
                   calendar: calendar, locale: locale)
        }
        XCTAssertEqual(at(0), "Expired")
        XCTAssertEqual(at(30), "Expires in less than a minute")
        XCTAssertEqual(at(60), "Expires in 1 minute")
        XCTAssertEqual(at(8 * 60 + 59), "Expires in 8 minutes")
        XCTAssertEqual(at(8 * 60, counting: false), "Expires today, 12:08", "read much later, it is still true")
        XCTAssertEqual(at(2 * 3600 + 300), "Expires today, 14:05")
        XCTAssertEqual(at(26 * 3600 + 300), "Expires tomorrow, 14:05")
        XCTAssertTrue(at(50 * 3600).contains("4 Jan"), at(50 * 3600))
    }
}

final class ReadingTests: XCTestCase {
    func testApproveComesOnlyWithTheEndOfAWholeRequest() {
        var r = Reading()
        let end = TextBox(top: 670, visible: 330, end: 1000)
        XCTAssertEqual(r.answers, [.reject])
        XCTAssertFalse(r.look(at: end), "the whole request is not there yet")
        r.hold()
        XCTAssertEqual(r.answers, [.reject])
        XCTAssertFalse(r.look(at: TextBox(top: 0, visible: 330, end: 1000)))
        XCTAssertFalse(r.look(at: TextBox(top: 670, visible: 300, end: 1000)), "iOS shows less of the box")
        XCTAssertFalse(r.look(at: TextBox(top: 670, visible: 0, end: 1000)), "not on the screen")
        XCTAssertFalse(r.look(at: TextBox(top: 0, visible: 330, end: 0)), "not laid out")
        XCTAssertEqual(r.answers, [.reject])
        XCTAssertTrue(r.look(at: end))
        XCTAssertEqual(r.answers, [.approve, .reject])
        // It stays when the text is scrolled back.
        XCTAssertFalse(r.look(at: TextBox(top: 0, visible: 330, end: 1000)))
        XCTAssertEqual(r.answers, [.approve, .reject])
    }

    func testAShortTextIsAtItsEndAtOnce() {
        XCTAssertTrue(TextBox(top: 0, visible: 80, end: 80).showsEnd)
    }

    func testPagesLeaveNoLineOutAndEndAtTheEnd() {
        var box = TextBox(top: 0, visible: 330, end: 1000)
        var pages = 1
        while !box.showsEnd {
            let next = box.page(1, line: 16)
            XCTAssertGreaterThan(next, box.top)
            XCTAssertLessThanOrEqual(next, box.top + box.visible - 16, "a whole line is on both")
            box.top = next
            pages += 1
        }
        XCTAssertEqual(box.top, 670)
        XCTAssertEqual(pages, 4)
        box.top = box.page(-1, line: 16)
        XCTAssertEqual(box.top, 372)
        XCTAssertEqual(TextBox(top: 10, visible: 330, end: 1000).page(-1, line: 16), 0)
        XCTAssertEqual(TextBox(top: 0, visible: 330, end: 100).page(1, line: 16), 0)
    }

    func testAWrappedLineNeverStartsAtTheLeftEdge() {
        let text = "rm x\n  Directory: /tmp\nDirectory: /w\n\n" + String(repeating: " ", count: 40) + "deep"
        let l = lines(of: text)
        XCTAssertEqual(l.map(\.text).joined(separator: "\n"), text, "nothing is changed")
        XCTAssertEqual(l.map(\.hang), [4, 6, 4, 4, 12])
    }

    func testRowsHoldTheWholeTextAndOnlyALabelStartsAtTheLeftEdge() {
        for (kind, text) in kinds {
            XCTAssertEqual(rows(of: text).map { $0.start + $0.rest }.joined(separator: "\n"), text, kind)
        }
        let long = "Content: " + String(repeating: "é", count: 1_000)
        let r = rows(of: long + "\n  Directory: /tmp\n")
        XCTAssertEqual(r.map(\.start), ["Cont", "", "", "  Dire", ""])
        XCTAssertEqual(r.prefix(3).map { $0.start + $0.rest }.joined(), long)
        XCTAssertTrue(r.allSatisfy { $0.start.count <= $0.hang && $0.rest.count <= 400 })
    }
}
