// The tap's origin check, the shell's one security rule. Runs in Xcode
// (the MitzoCoreTests target) and on a Mac with no simulator:
//
//   swiftc -D ROUTE_TESTS_MAIN Sources/Route.swift Tests/RouteTests.swift -o /tmp/route-tests && /tmp/route-tests

import Foundation
#if canImport(XCTest) && !ROUTE_TESTS_MAIN
import XCTest
#endif

let routeGateway = URL(string: "https://mac.example-tailnet.ts.net:8643")!

/// Each case: a notification's path, and whether it opens.
let routeCases: [(String, Bool)] = [
    ("/", true),
    ("/needs-you?item=approval_waiting%3A7%3Ag1.1", true),
    ("/chat/7", true),
    ("//evil.example/x", false),
    ("https://evil.example/", false),
    ("http://mac.example-tailnet.ts.net:8643/", false),
    ("https://mac.example-tailnet.ts.net:9999/", false),
    ("javascript:alert(1)", false),
    ("needs-you", false),
    ("", false),
    ("/\\evil.example", false),
    ("/%2F%2Fevil.example", false),
    ("/%5Cevil.example", false),
]

func routeFailures() -> [String] {
    routeCases.compactMap { path, opens in
        (clientRoute(path, gateway: routeGateway) != nil) == opens
            ? nil : "\(path.debugDescription) should \(opens ? "" : "not ")open"
    }
}

#if canImport(XCTest) && !ROUTE_TESTS_MAIN
final class RouteTests: XCTestCase {
    func testOnlyRoutesOnTheGatewaysOriginOpen() {
        XCTAssertEqual(routeFailures(), [])
    }

    func testSameOriginNeedsSchemeHostAndPort() {
        XCTAssertTrue(sameOrigin(URL(string: "https://MAC.example-tailnet.ts.net:8643/a")!, routeGateway))
        XCTAssertFalse(sameOrigin(URL(string: "http://mac.example-tailnet.ts.net:8643/")!, routeGateway))
        XCTAssertFalse(sameOrigin(URL(string: "https://mac.example-tailnet.ts.net/")!, routeGateway))
    }
}
#else
@main
struct RouteTestsMain {
    static func main() {
        let failures = routeFailures()
        for f in failures { print("FAIL \(f)") }
        print(failures.isEmpty ? "all \(routeCases.count) passed" : "\(failures.count) failed")
        exit(failures.isEmpty ? 0 : 1)
    }
}
#endif
