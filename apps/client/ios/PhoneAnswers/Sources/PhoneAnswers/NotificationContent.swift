#if canImport(UserNotifications)
import UserNotifications

extension UNMutableNotificationContent {
    /// Puts what was fetched in the notification, or why it could not be.
    public func show(_ fetched: Result<ApprovalRequest, NoRequest>, changed: Bool = false) {
        do {
            let shown = try Shown(try fetched.get(), changed: changed)
            title = shown.title
            subtitle = shown.chat
            body = shown.body
            userInfo.merge(shown.added) { _, new in new }
            categoryIdentifier = requestCategory
        } catch NoRequest.notWaiting {
            title = "No longer waiting"
            // There is nothing to answer, so not our view.
            categoryIdentifier = ""
        } catch {
            // The words of the push stay; the opened notification says why.
            userInfo.merge(Shown.problem(error as? NoRequest ?? .unexpected)) { _, new in new }
        }
    }
}
#endif
