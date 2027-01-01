import Foundation
import XCTest
@testable import PhoneAnswers

final class AnswerTests: XCTestCase {
    private func send(_ replies: [PostResult], _ choice: Choice = .approve) async throws -> (AnswerResult, StubTransport) {
        let t = StubTransport(replies)
        let r = await sendAnswer(
            choice, to: try whole("npm test").request, store: MemoryStore.ready(), transport: t)
        return (r, t)
    }

    private func outcome(_ name: String) -> PostResult { reply(["outcome": name]) }

    func testItSendsTheRequestUnchangedWithTheAnsweringSecret() async throws {
        for choice in Choice.allCases {
            let (_, t) = try await send([outcome("approved")], choice)
            XCTAssertEqual(t.sent.count, 1)
            XCTAssertEqual(t.sent[0].url, origin + "/api/phone/answer")
            XCTAssertEqual(t.sent[0].bearer, "the-answers-secret")
            XCTAssertEqual(
                json(t.sent[0].body),
                json(["request": named("npm test"), "answer": choice.rawValue]))
        }
    }

    func testEveryOutcomeOfTheGatewaysIsKnown() async throws {
        let names = ["approved", "rejected", "expired", "answered", "changed", "not_waiting",
                     "refused", "not_sent", "unknown"]
        for name in names {
            let (r, t) = try await send([outcome(name)])
            XCTAssertEqual(r.rawValue, name)
            XCTAssertEqual(t.sent.count, 1, name)
        }
        // The phone's own words are not the gateway's to say, nor is a new one.
        for name in ["offline", "sign_in", "unmatched", "something_new"] {
            let (r, _) = try await send([outcome(name)])
            XCTAssertEqual(r, .unknown, name)
        }
    }

    func testARefusalBeforeAnythingWasDone() async throws {
        let cases: [(PostResult, AnswerResult)] = [
            (refused(401, "not_signed_in"), .signIn),
            (refused(401, "login_expired"), .signIn),
            (refused(400, "bad_request"), .notTaken),
            (refused(403, "forbidden_origin"), .notTaken),
            (refused(503, "store_unavailable"), .notTaken),
            // Not certain that nothing was done.
            (refused(503, "something_new"), .unknown),
            (.reply(status: 502, body: Data("Bad gateway".utf8)), .unknown),
            (.reply(status: 200, body: Data()), .unknown),
            (.reply(status: 302, body: Data()), .unknown),
        ]
        for (given, want) in cases {
            let (r, t) = try await send([given])
            XCTAssertEqual(r, want, "\(given)")
            XCTAssertEqual(t.sent.count, 1)
        }
    }

    func testAnAnswerThatNeverLeftIsNotSentAgain() async throws {
        let (r, t) = try await send([.notSent("offline"), outcome("approved")])
        XCTAssertEqual(r, .offline)
        XCTAssertEqual(t.sent.count, 1)
    }

    func testALostReplyIsAskedForOnceMoreWithTheSameAnswer() async throws {
        let (r, t) = try await send([.lost("dropped"), outcome("rejected")], .reject)
        XCTAssertEqual(r, .rejected)
        XCTAssertEqual(t.sent.count, 2)
        XCTAssertEqual(json(t.sent[0].body), json(t.sent[1].body))
        let (lost, twice) = try await send([.lost("dropped"), .lost("dropped"), outcome("approved")])
        XCTAssertEqual(lost, .unknown)
        XCTAssertEqual(twice.sent.count, 2)
    }

    /// The first try may have been decided, whatever the second could not do.
    func testAfterALostReplyNothingSaysThatNothingWasDecided() async throws {
        let seconds: [PostResult] = [
            .notSent("offline"), outcome("not_sent"), refused(401, "login_expired"),
            refused(503, "store_unavailable"),
        ]
        for second in seconds {
            let (r, _) = try await send([.lost("dropped"), second])
            XCTAssertEqual(r, .unknown, "\(second)")
        }
    }

    func testWithoutItsSecretNothingIsSent() async throws {
        for store in [MemoryStore(), MemoryStore.ready()] {
            store.broken = !store.kept.isEmpty
            let t = StubTransport([outcome("approved")])
            let r = await sendAnswer(.approve, to: "{}", store: store, transport: t)
            XCTAssertEqual(r, .notSetUp)
            XCTAssertTrue(t.sent.isEmpty)
        }
    }

    func testWhatThePhoneSays() {
        for choice in Choice.allCases {
            for r in AnswerResult.allCases {
                let n = r.notice(for: choice)
                XCTAssertEqual(n == nil, r == .approved || r == .rejected, r.rawValue)
                // Only an answer that may have arrived is said to be in doubt.
                XCTAssertEqual(n?.title.hasPrefix("Not known") ?? false, r == .unknown, r.rawValue)
            }
        }
        XCTAssertEqual(AnswerResult.expired.notice(for: .approve)?.title, "Not approved: too late")
        XCTAssertEqual(AnswerResult.answered.notice(for: .reject)?.title, "Not rejected: already answered")
        XCTAssertEqual(AnswerResult.late.notice(for: .reject)?.title, "Not rejected: your answer came too late")
        XCTAssertEqual(AnswerResult.offline.notice(for: .approve)?.title, "Nothing was decided")
    }

    #if canImport(Darwin)
    func testAFailureIsNotSentOnlyWhenThatIsCertain() {
        func sent(_ code: URLError.Code, _ bytes: Int64) -> Bool {
            if case .lost = noReply(code, bodyBytesSent: bytes) { return true }
            return false
        }
        for code in [URLError.Code.notConnectedToInternet, .cannotFindHost, .cannotConnectToHost, .timedOut, .cancelled] {
            XCTAssertFalse(sent(code, 0), "\(code)")
            XCTAssertTrue(sent(code, 1), "\(code)")
        }
        for code in [URLError.Code.networkConnectionLost, .badServerResponse, .unknown] {
            XCTAssertTrue(sent(code, 0), "\(code)")
        }
    }
    #endif
}
