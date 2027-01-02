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

    /// Work that ends only when the test lets it, whatever else is asked of it,
    /// or after 20 seconds.
    private func deaf(until end: DispatchSemaphore) -> @Sendable () async -> String {
        {
            await withCheckedContinuation { c in
                DispatchQueue.global().async {
                    _ = end.wait(timeout: .now() + 20)
                    c.resume()
                }
            }
            return "much later"
        }
    }

    func testWorkThatIgnoresItsEndDoesNotHoldItUp() async {
        let end = DispatchSemaphore(value: 0)
        let (r, took) = await timed {
            await bounded(seconds: 0.05, grace: 0.05, late: "late", deaf(until: end))
        }
        XCTAssertEqual(r, "late")
        XCTAssertLessThan(took, 15)
        // The work ends only now, and its result goes nowhere: a second one
        // would stop the test.
        end.signal()
        try? await Task.sleep(nanoseconds: 300_000_000)
    }

    func testCancellingEndsItAsTheDeadlineDoes() async {
        let end = DispatchSemaphore(value: 0)
        defer { end.signal() }
        let (r, took) = await timed {
            let t = Task { await bounded(seconds: 30, grace: 0.05, late: "late", deaf(until: end)) }
            t.cancel()
            return await t.value
        }
        XCTAssertEqual(r, "late")
        XCTAssertLessThan(took, 15)
    }
}
