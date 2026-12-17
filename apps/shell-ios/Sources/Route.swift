// The shell's origin rules, Foundation only, so they are tested on a Mac
// without a simulator (see Tests/RouteTests.swift and the README).

import Foundation

/// Whether `url` is on `gateway`'s origin: the same scheme, host and port.
func sameOrigin(_ url: URL, _ gateway: URL) -> Bool {
    url.scheme?.lowercased() == gateway.scheme?.lowercased()
        && url.host?.lowercased() == gateway.host?.lowercased()
        && url.port == gateway.port
}

/// A client route from a notification, or nil if it is not one: a path on
/// the gateway's own origin, never another site. `//host`, a scheme,
/// backslashes and encoded slashes at the start are refused.
func clientRoute(_ path: String, gateway: URL) -> URL? {
    guard path.hasPrefix("/"), !path.hasPrefix("//"), !path.contains("\\"),
          !path.lowercased().hasPrefix("/%2f"), !path.lowercased().hasPrefix("/%5c"),
          let url = URL(string: path, relativeTo: gateway)?.absoluteURL,
          sameOrigin(url, gateway)
    else { return nil }
    return url
}
