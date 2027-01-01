import Foundation
import XCTest
@testable import PhoneAnswers

/// The iPhone's side with a gateway that has these requests, in turn; the
/// last one stays.
private final class Requests: @unchecked Sendable {
    private let lock = NSLock()
    private var left: [Result<ApprovalRequest, NoRequest>]
    private var count = 0

    init(_ all: [Result<ApprovalRequest, NoRequest>]) { left = all }

    var fetched: Int { lock.withLock { count } }

    func next() -> Result<ApprovalRequest, NoRequest> {
        lock.withLock {
            count += 1
            return left.count > 1 ? left.removeFirst() : left[0]
        }
    }

    var relay: PhoneRelay { PhoneRelay { _ in self.next() } }
}

/// Asks as the Watch does: both ways as the dictionaries that are sent.
private func over(_ relay: PhoneRelay) -> @Sendable (RelayAsk) async -> RelayReply? {
    { ask in
        guard let arrived = RelayAsk(message: ask.message) else { return nil }
        return RelayReply(message: await relay.reply(to: arrived).message)
    }
}

private func served(_ r: ApprovalRequest, _ ask: RelayAsk) async -> RelayReply? {
    await PhoneRelay { _ in .success(r) }.reply(to: ask)
}

final class RelayTests: XCTestCase {
    private let long = String(repeating: "é", count: PhoneRelay.most) + "x"

    /// Each kind, whether its text came with the notification or not, can be
    /// approved and rejected: the button is for the request the iPhone holds.
    func testEveryKindCanBeAnsweredOnTheWatch() async throws {
        for (kind, text) in kinds {
            let r = try whole(text)
            let added = try Shown(r).added
            let onPhone = try XCTUnwrap(Carried(userInfo: added))
            let relay = Requests([.success(r)]).relay
            for userInfo: [String: Any] in [added, ["key": "k"]] {
                let (carried, shown) = try await watchRequest(of: userInfo, ask: over(relay)).get()
                XCTAssertEqual(shown, r, kind)
                var reading = Reading()
                reading.hold()
                XCTAssertEqual(reading.answers, [.reject], kind)
                XCTAssertTrue(reading.look(at: TextBox(top: 0, visible: 90, end: 90)))
                XCTAssertEqual(reading.answers, [.approve, .reject], kind)
                for choice in reading.answers {
                    XCTAssertEqual(Press(answerButton(choice, for: carried, at: Date()), on: onPhone), .answer(choice), kind)
                }
            }
        }
    }

    func testALongTextComesInPartsFromOneFetch() async throws {
        let r = try whole(long)
        let requests = Requests([.success(r)])
        let relay = requests.relay
        let (carried, shown) = try await watchRequest(
            of: ["key": "k"].merging(try Shown(r).added) { a, _ in a }, ask: over(relay)).get()
        XCTAssertEqual(shown, r)
        XCTAssertTrue(carried.matches(r))
        XCTAssertEqual(requests.fetched, 1)
        for from in [0, PhoneRelay.most, 2 * PhoneRelay.most] {
            guard case .part(let p) = await relay.reply(to: RelayAsk(item: "k", from: from)) else { return XCTFail() }
            XCTAssertLessThanOrEqual(p.bytes.count, PhoneRelay.most)
        }
    }

    func testATextThatChangesBetweenPartsIsAskedForAgain() async throws {
        let (old, new) = (try whole(long), try whole(long + "y"))
        let requests = Requests([.success(old), .success(new)])
        let asked = Requests([.failure(.changed)])
        let got = await fetchFromPhone(item: "k") { ask in
            // iOS ended the app on the iPhone after the first part.
            if ask.from > 0, asked.fetched == 0 {
                _ = asked.next()
                return await requests.relay.reply(to: ask)
            }
            return await served(new, ask)
        }
        XCTAssertEqual(try got.get(), new)
        let always = await fetchFromPhone(item: "k") { ask in
            ask.from == 0 ? await served(old, ask) : .again
        }
        XCTAssertEqual(always, .failure(.changed))
    }

    func testARequestThatIsNotTheNotificationsIsNotShown() async throws {
        let relay = Requests([.success(try whole(long + "y"))]).relay
        let got = await watchRequest(
            of: ["key": "k"].merging(try Shown(try whole(long)).added) { a, _ in a }, ask: over(relay))
        XCTAssertThrowsError(try got.get()) { XCTAssertEqual($0 as? NoRequest, .changed) }
    }

    func testWhyThereIsNoRequest() async throws {
        func why(_ userInfo: [String: Any], _ ask: @Sendable (RelayAsk) async -> RelayReply?) async -> NoRequest? {
            guard case .failure(let w) = await watchRequest(of: userInfo, ask: ask) else { return nil }
            return w
        }
        for w in NoRequest.allCases {
            let relay = Requests([.failure(w)]).relay
            let fromPhone = await why(["key": "k"], over(relay))
            XCTAssertEqual(fromPhone, w)
            let withIt = await why(Shown.problem(w)) { _ in XCTFail("asked"); return nil }
            XCTAssertEqual(withIt, w)
        }
        let away = await why(["key": "k"]) { _ in nil }
        XCTAssertEqual(away, .noPhone)
        let noKey = await why([:]) { _ in nil }
        XCTAssertEqual(noKey, .unexpected)
        let empty = await why(["key": "k"]) { _ in RelayReply(message: [:]) }
        XCTAssertEqual(empty, .unexpected)
    }

    /// The gateway could be given an answer only to what the Watch showed.
    func testTheIPhoneKnowsWhichRequestItGaveTheWatch() async throws {
        let r = try whole("npm test")
        let relay = Requests([.success(r)]).relay
        let before = await relay.given(for: "k")
        XCTAssertNil(before)
        let (carried, _) = try await watchRequest(of: ["key": "k"], ask: over(relay)).get()
        let given = await relay.given(for: "k")
        XCTAssertEqual(given, carried)
        XCTAssertEqual(Press(answerButton(.approve, for: carried), on: given), .answer(.approve))
        let other = await relay.given(for: "another")
        XCTAssertNil(other)
    }
}
