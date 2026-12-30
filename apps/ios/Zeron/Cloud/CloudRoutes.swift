import UIKit

@MainActor
enum CloudRoutes {
    static let outOfCreditsMessage = "Out of Cloud credits"

    static func openBilling(app: AppModel, from host: UIViewController) {
        let billing = BillingViewController(app: app)
        billing.navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak billing] _ in
            billing?.dismiss(animated: true)
        })
        let nav = UINavigationController(rootViewController: billing)
        nav.modalPresentationStyle = .pageSheet
        (host.presentedViewController ?? host).present(nav, animated: true)
    }

    static func showOutOfCredits(app: AppModel, from host: UIViewController, above anchor: UIView? = nil) {
        UINotificationFeedbackGenerator().notificationOccurred(.warning)
        Toast.show(outOfCreditsMessage, action: "Add credits", in: host.view.window, above: anchor) { [weak host] in
            guard let host else { return }
            openBilling(app: app, from: host)
        }
    }

    static func isOutOfCredits(_ error: Error) -> Bool {
        CloudStore.message(error).localizedCaseInsensitiveContains("out of Cloud credits")
    }
}
