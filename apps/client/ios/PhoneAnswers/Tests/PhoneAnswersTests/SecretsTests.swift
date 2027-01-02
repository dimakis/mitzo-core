import Foundation
import XCTest
@testable import PhoneAnswers

final class SecretsTests: XCTestCase {
    func testTheDigestIsSha256OfTheTextInLowercaseHexadecimal() {
        // From FIPS 180-4's examples, and one longer than a block.
        XCTAssertEqual(sha256Hex(""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        XCTAssertEqual(sha256Hex("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        XCTAssertEqual(
            sha256Hex("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1")
    }

    func testTheTwoSecretsAreMadeOnceAndKept() throws {
        let store = MemoryStore()
        let first = try secretDigests(for: origin, in: store)
        let reads = try XCTUnwrap(store.kept[.reads])
        let answers = try XCTUnwrap(store.kept[.answers])
        XCTAssertNotEqual(reads.secret, answers.secret)
        for s in [reads, answers] {
            XCTAssertEqual(s.origin, origin)
            // 32 bytes in base64url, which needs no escaping in a header.
            XCTAssertEqual(s.secret.count, 43)
            XCTAssertNil(s.secret.range(of: "[^A-Za-z0-9_-]", options: .regularExpression))
        }
        // Of the text that is sent, not of the bytes it stands for.
        XCTAssertEqual(first.reads, sha256Hex(reads.secret))
        XCTAssertEqual(first.answers, sha256Hex(answers.secret))
        XCTAssertEqual(try secretDigests(for: origin, in: store), first)
    }

    func testAnotherGatewayGetsOtherSecrets() throws {
        let store = MemoryStore()
        let first = try secretDigests(for: origin, in: store)
        let other = try secretDigests(for: "https://other.example:8643", in: store)
        XCTAssertNotEqual(first.reads, other.reads)
        XCTAssertNotEqual(first.answers, other.answers)
        XCTAssertEqual(store.kept[.reads]?.origin, "https://other.example:8643")
    }

    func testAStoreThatCannotBeReadReplacesNothing() throws {
        let store = MemoryStore.ready()
        let before = store.kept
        store.broken = true
        XCTAssertThrowsError(try secretDigests(for: origin, in: store)) {
            XCTAssertEqual($0 as? SecretError, .store(-25308))
        }
        XCTAssertEqual(store.kept, before)
    }

    #if canImport(Security)
    func testAnAppWithoutItsKeychainGroupsSaysSo() {
        // The test's own bundle names none.
        let store = KeychainStore(bundle: Bundle(for: Self.self))
        XCTAssertThrowsError(try store.read(.answers)) {
            XCTAssertEqual($0 as? SecretError, .notConfigured)
        }
    }
    #endif
}
