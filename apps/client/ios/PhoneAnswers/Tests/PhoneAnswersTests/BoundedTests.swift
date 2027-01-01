import Foundation
import XCTest
@testable import PhoneAnswers

final class BoundedTests: XCTestCase {
    private func timed(_ run: () async -> String) async -> (String, TimeInterval) {
        let start = Date()
        let r = await run()
        return (r, Date().timeIntervalSince(start))
    }

    func testItGivesTheResult() async {
        let r = await bounded(seconds: 30, late: "late") { "done" }
        XCTAssertEqual(r, "done")
    }

    func testAtTheDeadlineTheWorkCanStillSayWhatItKnows() async {
        let (r, took) = await timed {
            await bounded(seconds: 0.05, grace: 20, late: "late") {
                try? await Task.sleep(nanoseconds: 30_000_000_000)
                return "stopped"
            }
        }
        XCTAssertEqual(r, "stopped")
        XCTAssertLessThan(took, 10)
    }

    /// Ends after a second whatever is asked of it.
    private static let deaf: @Sendable () async -> String = {
        await withCheckedContinuation { c in
            DispatchQueue.global().asyncAfter(deadline: .now() + 1) { c.resume() }
        }
        return "much later"
    }

    func testWorkThatIgnoresItsEndDoesNotHoldItUp() async {
        let (r, took) = await timed {
            await bounded(seconds: 0.05, grace: 0.05, late: "late", Self.deaf)
        }
        XCTAssertEqual(r, "late")
        XCTAssertLessThan(took, 0.9)
        // The work ends after this, and its result goes nowhere: a second one
        // would stop the test.
        try? await Task.sleep(nanoseconds: 1_200_000_000)
    }

    func testCancellingEndsItAsTheDeadlineDoes() async {
        let (r, took) = await timed {
            let t = Task { await bounded(seconds: 30, grace: 0.05, late: "late", Self.deaf) }
            t.cancel()
            return await t.value
        }
        XCTAssertEqual(r, "late")
        XCTAssertLessThan(took, 0.9)
    }
}
