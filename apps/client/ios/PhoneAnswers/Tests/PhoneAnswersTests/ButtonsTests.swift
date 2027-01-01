import Foundation
import XCTest
@testable import PhoneAnswers
#if canImport(UserNotifications)
import UserNotifications
#endif

final class ButtonsTests: XCTestCase {
    private func carried(_ text: String) throws -> Carried { Carried(try whole(text), changed: false) }

    /// Two notifications can be open in one view, and iOS does not say which
    /// one a button is then for.
    func testAnAnswerCountsOnlyForTheRequestThatWasShown() throws {
        let (shown, other) = (try carried("npm test"), try carried("rm -r build"))
        for choice in Choice.allCases {
            let id = answerButton(choice, for: shown)
            XCTAssertEqual(Press(id, on: shown), .answer(choice))
            XCTAssertEqual(Press(id, on: other), .answerToAnother(choice))
            XCTAssertEqual(Press(id, on: nil), .answerToAnother(choice))
        }
        XCTAssertNotEqual(answerButton(.approve, for: shown), answerButton(.reject, for: shown))
    }

    /// So an answer that the Watch kept while the iPhone was away does not
    /// count, even if the request still waits.
    func testAnAnswerFromTheWatchCountsOnlyForAShortTime() throws {
        let (shown, other) = (try carried("npm test"), try carried("rm -r build"))
        let made = Date(timeIntervalSince1970: 1_798_800_000.25)
        for choice in Choice.allCases {
            let id = answerButton(choice, for: shown, at: made)
            func after(_ seconds: TimeInterval) -> Press { Press(id, on: shown, now: made + seconds) }
            XCTAssertEqual(after(0), .answer(choice))
            XCTAssertEqual(after(buttonAge), .answer(choice))
            XCTAssertEqual(after(answerLimit), .answer(choice))
            XCTAssertEqual(after(answerLimit + 0.1), .late(choice))
            XCTAssertEqual(after(3600), .late(choice))
            XCTAssertEqual(after(-4), .answer(choice), "the clocks differ a little")
            XCTAssertEqual(after(-6), .late(choice))
            XCTAssertEqual(Press(id, on: other, now: made), .answerToAnother(choice))
            for broken in ["", "x", "1:2"] {
                XCTAssertEqual(Press(answerButton(choice, for: shown) + ":" + broken, on: shown), .late(choice))
            }
        }
        XCTAssertGreaterThanOrEqual(answerLimit, 2 * buttonAge, "a tap just before the next button has time")
    }

    /// The one iOS shows where the app's own view did not load.
    func testTheRegisteredRejectIsForItsOwnNotification() throws {
        XCTAssertEqual(Press(rejectButton, on: try carried("npm test")), .answer(.reject))
        XCTAssertEqual(Press(rejectButton, on: nil), .answerToAnother(.reject), "nothing to name in an answer")
    }

    func testRejectIsRegisteredOnlyForARequestAndUntilTheWatchAppIsThere() {
        XCTAssertEqual(
            registeredButtons(watchApp: false),
            [approvalCategory: [reviewButton], requestCategory: [rejectButton, reviewButton]])
        XCTAssertEqual(
            registeredButtons(watchApp: true), [approvalCategory: [reviewButton], requestCategory: [reviewButton]])
    }

    func testAnyOtherButtonIsNoAnswer() throws {
        let c = try carried("npm test")
        for id in [reviewButton, "com.apple.UNNotificationDefaultActionIdentifier", "approve", ""] {
            XCTAssertEqual(Press(id, on: c), .other, id)
        }
        XCTAssertEqual(Press("approve:", on: c), .other)
    }

    func testASecretGoesOnlyToASecureAddress() throws {
        func origin(_ s: String) throws -> String? { gatewayOrigin(try XCTUnwrap(URL(string: s))) }
        XCTAssertEqual(try origin("https://mac.example:8643/chats?x=1"), "https://mac.example:8643")
        XCTAssertEqual(try origin("https://mac.example"), "https://mac.example")
        XCTAssertNil(try origin("http://mac.example:8643"))
        XCTAssertNil(try origin("capacitor://localhost"))
    }

    #if canImport(UserNotifications)
    private func pushed() -> UNMutableNotificationContent {
        let c = UNMutableNotificationContent()
        c.title = "Approval waiting"
        c.body = "Fix the login test"
        c.categoryIdentifier = approvalCategory
        c.userInfo = ["key": "k", "path": "/needs-you"]
        return c
    }

    func testAFetchedRequestIsPutInTheNotification() throws {
        let c = pushed()
        c.show(.success(try whole("npm test")))
        XCTAssertEqual(c.title, "Approve Bash?")
        XCTAssertEqual(c.subtitle, "Fix the login test")
        XCTAssertEqual(c.categoryIdentifier, requestCategory, "the one with Reject")
        XCTAssertTrue(c.body.hasPrefix("npm test\n\nExpire"))
        XCTAssertEqual(Carried(userInfo: c.userInfo)?.whole, try whole("npm test"))
        XCTAssertEqual(c.userInfo["path"] as? String, "/needs-you", "what Review opens")
    }

    func testWhatCouldNotBeFetchedKeepsThePushsWords() {
        for why in NoRequest.allCases where why != .notWaiting {
            let c = pushed()
            c.show(.failure(why))
            XCTAssertEqual(c.title, "Approval waiting")
            XCTAssertEqual(c.body, "Fix the login test")
            XCTAssertEqual(c.categoryIdentifier, approvalCategory)
            XCTAssertEqual(Shown.problem(in: c.userInfo), why)
            XCTAssertNil(Carried(userInfo: c.userInfo))
        }
        let c = pushed()
        c.show(.failure(.notWaiting))
        XCTAssertEqual(c.title, "No longer waiting")
        XCTAssertEqual(c.categoryIdentifier, "")
    }
    #endif
}
