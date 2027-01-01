import Foundation
#if canImport(CryptoKit)
import CryptoKit

/// The SHA-256 of `text`'s UTF-8 bytes, in lowercase hexadecimal.
func sha256Hex(_ text: String) -> String {
    SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
}
#else
/// The same where there is no CryptoKit: on Linux, where CI runs this
/// package's tests. No app is built with it.
func sha256Hex(_ text: String) -> String {
    // The first 32 bits of the fraction of a prime's square or cube root.
    func root(_ n: Int, _ power: Double) -> UInt32 {
        let r = pow(Double(n), power)
        return UInt32((r - r.rounded(.down)) * 4_294_967_296)
    }
    let primes = (2...311).filter { n in !(2..<n).contains { n % $0 == 0 } }
    let k = primes.map { root($0, 1.0 / 3) }
    var h = primes.prefix(8).map { root($0, 0.5) }

    var bytes = Array(text.utf8)
    let bits = UInt64(bytes.count) * 8
    bytes.append(0x80)
    while bytes.count % 64 != 56 { bytes.append(0) }
    for shift in stride(from: UInt64(56), through: 0, by: -8) {
        bytes.append(UInt8(truncatingIfNeeded: bits >> shift))
    }

    func turn(_ x: UInt32, _ n: UInt32) -> UInt32 { (x >> n) | (x << (32 - n)) }
    for start in stride(from: 0, to: bytes.count, by: 64) {
        var w: [UInt32] = []
        for i in 0..<16 {
            var word: UInt32 = 0
            for j in 0..<4 { word = word << 8 | UInt32(bytes[start + 4 * i + j]) }
            w.append(word)
        }
        for i in 16..<64 {
            let (a, b) = (w[i - 15], w[i - 2])
            let s0 = turn(a, 7) ^ turn(a, 18) ^ (a >> 3)
            let s1 = turn(b, 17) ^ turn(b, 19) ^ (b >> 10)
            w.append(w[i - 16] &+ s0 &+ w[i - 7] &+ s1)
        }
        var v = h
        for i in 0..<64 {
            let s1 = turn(v[4], 6) ^ turn(v[4], 11) ^ turn(v[4], 25)
            let choice = (v[4] & v[5]) ^ (~v[4] & v[6])
            let t1 = v[7] &+ s1 &+ choice &+ k[i] &+ w[i]
            let s0 = turn(v[0], 2) ^ turn(v[0], 13) ^ turn(v[0], 22)
            let most = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2])
            v = [t1 &+ s0 &+ most, v[0], v[1], v[2], v[3] &+ t1, v[4], v[5], v[6]]
        }
        for i in 0..<8 { h[i] = h[i] &+ v[i] }
    }
    return h.map { String(format: "%08x", $0) }.joined()
}
#endif
