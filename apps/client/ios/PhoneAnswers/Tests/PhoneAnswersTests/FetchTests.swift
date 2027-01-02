import Foundation
import XCTest
@testable import PhoneAnswers

final class FetchTests: XCTestCase {
    private func fetch(_ replies: [PostResult]) async -> (Result<ApprovalRequest, NoRequest>, StubTransport) {
        let transport = StubTransport(replies)
        let r = await fetchRequest(item: "approval_waiting:s1:o1", store: MemoryStore.ready(), transport: transport, wait: 0)
        return (r, transport)
    }

    private func assertNone(
        _ replies: [PostResult], _ why: NoRequest, file: StaticString = #filePath, line: UInt = #line
    ) async {
        let (r, _) = await fetch(replies)
        XCTAssertEqual(r, .failure(why), file: file, line: line)
    }

    func testARequestInOnePart() async throws {
        let (r, t) = await fetch([part(of: "npm test\nDirectory: /w")])
        XCTAssertEqual(try r.get(), try whole("npm test\nDirectory: /w"))
        XCTAssertEqual(t.sent.count, 1)
        XCTAssertEqual(t.sent[0].url, origin + "/api/phone/request")
        XCTAssertEqual(t.sent[0].bearer, "the-reads-secret")
        XCTAssertEqual(json(t.sent[0].body), json(["item": "approval_waiting:s1:o1", "from": 0]))
    }

    func testPartsAreJoinedByBytesNotCharacters() async throws {
        let text = String(repeating: "é", count: 10) + "end"
        let (r, t) = await fetch([
            part(of: text, most: 8), part(of: text, from: 8, most: 8), part(of: text, from: 16, most: 8),
        ])
        XCTAssertEqual(try r.get().text, text)
        XCTAssertEqual(t.sent.map { $0.body["from"] as? Int }, [0, 8, 16])
    }

    func testATextThatChangesBetweenPartsIsFetchedAgain() async throws {
        let (old, new) = ("one and two", "one and six")
        let (r, t) = await fetch([part(of: old, most: 4), part(of: new, from: 4), part(of: new)])
        XCTAssertEqual(try r.get().text, new)
        XCTAssertEqual(t.sent.map { $0.body["from"] as? Int }, [0, 4, 0])
        // It became shorter, and the gateway has no part there.
        let (again, _) = await fetch([part(of: old, most: 4), refused(400, "bad_request"), part(of: "one")])
        XCTAssertEqual(try again.get().text, "one")
        // It never holds still.
        let twice = [part(of: old, most: 4), part(of: new, from: 4)]
        await assertNone(twice + twice + twice, .changed)
    }

    /// Nothing is held, so nothing can be answered, unless the text is whole.
    func testATextThatIsNotWholeIsRefused() async {
        func changed(_ edit: (inout [String: Any]) -> Void) -> PostResult {
            guard case .reply(_, let body) = part(of: "npm test"),
                  var o = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any] else {
                return .notSent("")
            }
            edit(&o)
            return reply(o)
        }
        await assertNone([changed { $0["text"] = "npm tesu" }], .unexpected)
        await assertNone([changed { $0["length"] = 9 }], .unexpected)
        await assertNone([changed { $0["request"] = nil }], .unexpected)
        await assertNone([changed { $0["digest"] = nil }], .unexpected)
        await assertNone([changed { $0["next"] = 3 }], .unexpected)
        await assertNone([changed { $0["text"] = ""; $0["next"] = 0 }], .unexpected)
        await assertNone([changed { $0["text"] = ""; $0["length"] = 0; $0["digest"] = digest("") }], .unexpected)
        await assertNone([changed { $0["length"] = longestText + 1 }], .tooLong)
    }

    func testWhyThereIsNoRequest() async {
        await assertNone([reply(["waiting": false])], .notWaiting)
        // The gateway may add reasons: one this app does not know is the same.
        for why in ["content_missing", "earlier_missing", "something_new"] {
            await assertNone([reply([
                "waiting": true, "title": "Approval waiting", "chat": "c", "expires_at": 1, "text": "",
                "next": NSNull(), "length": 0, "cannot_show": why,
            ])], .cannotShow)
        }
        await assertNone([refused(401, "not_signed_in")], .signIn)
        await assertNone([refused(401, "login_expired")], .signIn)
        await assertNone([refused(503, "kernel_unreachable")], .unreachable)
        await assertNone([.notSent("offline")], .unreachable)
        await assertNone([.lost("dropped")], .unreachable)
        await assertNone([part(of: "one and two", most: 4), .lost("dropped")], .unreachable)
        await assertNone([refused(400, "bad_request")], .unexpected)
        await assertNone([.reply(status: 200, body: Data("<html>".utf8))], .unexpected)
    }

    func testItAsksAgainWhileTheGatewayCatchesUp() async throws {
        let behind = refused(503, "index_behind")
        let (r, t) = await fetch([behind, behind, behind, behind, part(of: "npm test")])
        XCTAssertEqual(try r.get(), try whole("npm test"))
        XCTAssertEqual(t.sent.count, 5)
        // Until the deadline of whoever asked.
        let never = StubTransport(Array(repeating: behind, count: 1_000))
        let late = await bounded(seconds: 0.2, late: .failure(.unexpected)) {
            await fetchRequest(item: "i", store: MemoryStore.ready(), transport: never, wait: 0.05)
        }
        XCTAssertEqual(late, .failure(.unreachable))
        XCTAssertLessThan(never.sent.count, 20)
    }

    func testWithoutItsSecretItAsksNobody() async {
        for store in [MemoryStore(), MemoryStore.ready()] {
            store.broken = !store.kept.isEmpty
            let t = StubTransport([part(of: "npm test")])
            let r = await fetchRequest(item: "i", store: store, transport: t)
            XCTAssertEqual(r, .failure(.notSetUp))
            XCTAssertTrue(t.sent.isEmpty)
        }
    }
}
