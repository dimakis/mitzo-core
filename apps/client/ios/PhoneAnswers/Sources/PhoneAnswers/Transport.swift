import Foundation

/// What became of one POST to the gateway.
public enum PostResult: Equatable, Sendable {
    case reply(status: Int, body: Data)
    /// It certainly never reached the gateway. With a code for the log.
    case notSent(String)
    /// It may have: there was no reply.
    case lost(String)
}

public protocol Transport: Sendable {
    func post(_ url: URL, bearer: String, body: Data) async -> PostResult
}

/// The gateway's own code in a refusal, `{"gateway": {"code"}}`.
func refusalCode(_ body: Data) -> String? {
    let whole = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any]
    return (whole?["gateway"] as? [String: Any])?["code"] as? String
}

#if canImport(Darwin)
/// The real one. It keeps nothing on disk, follows no redirect (a secret goes
/// to the gateway and nowhere else) and never waits for a connection.
/// The gateway may take ten seconds: it first reads its log to the end.
public final class URLSessionTransport: Transport {
    private let session: URLSession

    public init(timeout: TimeInterval = 15) {
        let c = URLSessionConfiguration.ephemeral
        c.timeoutIntervalForRequest = timeout
        c.waitsForConnectivity = false
        c.urlCache = nil
        c.httpCookieStorage = nil
        session = URLSession(configuration: c, delegate: NoRedirects(), delegateQueue: nil)
    }

    deinit { session.finishTasksAndInvalidate() }

    public func post(_ url: URL, bearer: String, body: Data) async -> PostResult {
        var r = URLRequest(url: url)
        r.httpMethod = "POST"
        r.httpBody = body
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        r.setValue("Bearer \(bearer)", forHTTPHeaderField: "Authorization")
        let running = Running()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { done in
                let task = session.dataTask(with: r) { data, response, error in
                    if let http = response as? HTTPURLResponse, let data, error == nil {
                        done.resume(returning: .reply(status: http.statusCode, body: data))
                    } else {
                        let code = (error as? URLError)?.code ?? .unknown
                        done.resume(returning: noReply(code, bodyBytesSent: running.bytesSent))
                    }
                }
                running.start(task)
            }
        } onCancel: {
            running.cancel()
        }
    }
}

/// A failure is "not sent" only when that is certain: a connection was never
/// made, or the time ran out with none of the body sent. Anything else may
/// have arrived.
func noReply(_ code: URLError.Code, bodyBytesSent: Int64) -> PostResult {
    let name = "url_error_\(code.rawValue)"
    switch code {
    case .notConnectedToInternet, .cannotFindHost, .dnsLookupFailed, .cannotConnectToHost,
         .dataNotAllowed, .internationalRoamingOff, .callIsActive, .secureConnectionFailed,
         .serverCertificateUntrusted, .serverCertificateHasUnknownRoot,
         .serverCertificateHasBadDate, .serverCertificateNotYetValid,
         .appTransportSecurityRequiresSecureConnection, .badURL, .unsupportedURL:
        return bodyBytesSent == 0 ? .notSent(name) : .lost(name)
    case .timedOut, .cancelled:
        return bodyBytesSent == 0 ? .notSent(name) : .lost(name)
    default:
        return .lost(name)
    }
}

private final class NoRedirects: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _ session: URLSession, task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        completionHandler(nil)
    }
}

/// The task, for a cancellation that can come before it has started.
private final class Running: @unchecked Sendable {
    private let lock = NSLock()
    private var task: URLSessionTask?
    private var cancelled = false

    var bytesSent: Int64 { lock.withLock { task?.countOfBytesSent ?? 0 } }

    func start(_ t: URLSessionTask) {
        let stop = lock.withLock { () -> Bool in
            task = t
            return cancelled
        }
        t.resume()
        if stop { t.cancel() }
    }

    func cancel() {
        let t = lock.withLock { () -> URLSessionTask? in
            cancelled = true
            return task
        }
        t?.cancel()
    }
}
#endif
