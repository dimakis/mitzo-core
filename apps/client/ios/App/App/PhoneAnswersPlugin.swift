import Capacitor
import PhoneAnswers
import os

private let log = Logger(subsystem: "dev.mitzo.core", category: "secrets")

/// Gives the client the digests of this phone's two notification secrets,
/// which it registers with the gateway. The secrets never reach JavaScript.
@objc(PhoneAnswersPlugin)
public class PhoneAnswersPlugin: CAPPlugin, CAPBridgedPlugin {
    public let identifier = "PhoneAnswersPlugin"
    public let jsName = "PhoneAnswers"
    public let pluginMethods: [CAPPluginMethod] = [
        CAPPluginMethod(name: "digests", returnType: CAPPluginReturnPromise)
    ]

    @objc func digests(_ call: CAPPluginCall) {
        // The address is the app's own setting, not something a page says.
        guard let url = bridge?.config.serverURL, let origin = gatewayOrigin(url) else {
            call.reject("The app has no gateway address", "no_gateway")
            return
        }
        do {
            let d = try secretDigests(for: origin, in: KeychainStore())
            call.resolve(["reads": d.reads, "answers": d.answers])
        } catch {
            log.error("no secrets: \(String(describing: error), privacy: .public)")
            call.reject("The Keychain did not give the secrets", "keychain", error)
        }
    }
}

/// Capacitor's own, with the plugin above and the app's notification delegate.
final class MitzoViewController: CAPBridgeViewController {
    override func capacitorDidLoad() {
        bridge?.registerPluginInstance(PhoneAnswersPlugin())
        if let router = bridge?.notificationRouter {
            (UIApplication.shared.delegate as? AppDelegate)?.answers.attach(router)
        }
    }
}
