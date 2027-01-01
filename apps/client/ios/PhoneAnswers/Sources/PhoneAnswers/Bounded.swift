import Foundation

/// Runs `operation` and ends by a deadline whatever it does, because iOS ends
/// an app that holds on. At the deadline, or when the task is cancelled, the
/// operation is cancelled and has `grace` seconds to say what it knows; after
/// that the result is `late`.
public func bounded<Value: Sendable>(
    seconds: TimeInterval, grace: TimeInterval = 1, late: Value,
    _ operation: @escaping @Sendable () async -> Value
) async -> Value {
    let work = Work(grace: grace, late: late)
    return await withTaskCancellationHandler {
        await withCheckedContinuation { done in
            work.start(seconds: seconds, operation) { done.resume(returning: $0) }
        }
    } onCancel: {
        work.stop()
    }
}

/// It gives its result once. A task group would not do: it waits for a child
/// that ignores its cancellation.
private final class Work<Value: Sendable>: @unchecked Sendable {
    /// Its `withLock` does not need iOS 16: the SDK declares it for iOS 8 and
    /// macOS 10.10 on, and compiles it into the app as `lock` and `unlock`.
    /// The one that needs iOS 16 is `OSAllocatedUnfairLock`'s.
    private let lock = NSLock()
    private let grace: TimeInterval
    private let late: Value
    private var stopped = false
    private var done: (@Sendable (Value) -> Void)?
    private var work: Task<Void, Never>?
    private var clock: Task<Void, Never>?

    init(grace: TimeInterval, late: Value) {
        self.grace = grace
        self.late = late
    }

    func start(
        seconds: TimeInterval, _ operation: @escaping @Sendable () async -> Value,
        done: @escaping @Sendable (Value) -> Void
    ) {
        // Locked until all is kept, so that neither can finish before that.
        let already = lock.withLock { () -> Bool in
            self.done = done
            work = Task { self.finish(await operation()) }
            clock = Task {
                if await pause(seconds) { self.stop() }
            }
            return stopped
        }
        if already { stop() }
    }

    func stop() {
        let work = lock.withLock { () -> Task<Void, Never>? in
            stopped = true
            return self.work
        }
        guard let work else { return }
        work.cancel()
        Task {
            _ = await pause(grace)
            self.finish(self.late)
        }
    }

    private func finish(_ value: Value) {
        let (tell, clock) = lock.withLock { () -> ((@Sendable (Value) -> Void)?, Task<Void, Never>?) in
            defer { (self.done, self.work, self.clock) = (nil, nil, nil) }
            return (self.done, self.clock)
        }
        clock?.cancel()
        tell?(value)
    }
}

/// False if it was cancelled.
func pause(_ seconds: TimeInterval) async -> Bool {
    do {
        try await Task.sleep(nanoseconds: UInt64(max(0, seconds) * 1_000_000_000))
        return true
    } catch {
        return false
    }
}
