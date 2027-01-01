import PhoneAnswers
import SwiftUI

/// The small Watch app. It is there for its view of a waiting approval's
/// notification; it holds no login and no secret, and talks only to the
/// iPhone.
@main
struct WatchApp: App {
    var body: some Scene {
        WindowGroup {
            ScrollView {
                Text("""
                Approvals come here as notifications. Open one to read the request and answer it. \
                Your iPhone sends the answer.

                Everything else is in Mitzo on your iPhone.
                """)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        WKNotificationScene(controller: ApprovalController.self, category: approvalCategory)
        WKNotificationScene(controller: ApprovalController.self, category: requestCategory)
    }
}
