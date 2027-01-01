import UIKit

final class MainTabController: UIViewController, AppRouter {
    private let app: AppModel

    init(app: AppModel) {
        self.app = app
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    private lazy var sessionsList = SessionsViewController(app: app)
    private lazy var nav = sessionsNav()
    private var voiceToken: AnyObject?
    private var appToken: AnyObject?

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        addChild(nav)
        nav.view.frame = view.bounds
        nav.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(nav.view)
        nav.didMove(toParent: self)
        voiceToken = app.voice.observe { [weak self] in self?.updateBottomBar() }
        appToken = app.observe { [weak self] in self?.updateBottomBar() }
    }

    override var childForStatusBarStyle: UIViewController? { nav }

    private func sessionsNav() -> UINavigationController {
        sessionsList.enableToolbarSearch()
        updateBottomBar()
        let nav = Self.nav(sessionsList)
        nav.isToolbarHidden = false
        nav.toolbar.tintColor = Palette.text
        return nav
    }

    private lazy var settingsItem: UIBarButtonItem = {
        let item = UIBarButtonItem(image: UIImage(systemName: "gearshape"), primaryAction: UIAction { [weak self] _ in self?.showSettings() })
        item.accessibilityLabel = "Settings"
        item.accessibilityIdentifier = "bottom-settings"
        return item
    }()

    private lazy var voiceItem: UIBarButtonItem = {
        let item = UIBarButtonItem(title: nil, image: UIImage(systemName: "waveform"), primaryAction: UIAction { [weak self] _ in
            guard let self else { return }
            self.openVoice(app: self.app, source: nil)
        }, menu: voiceMenu(app: app))
        return item
    }()

    private lazy var composeItem: UIBarButtonItem = {
        let item = UIBarButtonItem(image: UIImage(systemName: "square.and.pencil"), primaryAction: UIAction { [weak self] _ in self?.presentNewSession(prompt: nil) })
        item.menu = NewSessionMenu.make { [weak self] in self }
        item.style = .prominent
        item.tintColor = Palette.text
        item.accessibilityLabel = "New session"
        item.accessibilityIdentifier = "new-session"
        return item
    }()

    private var shownBar: (live: Bool, voice: Bool)?
    private func updateBottomBar() {
        let voice = app.voice
        let state = (live: voice.live, voice: voice.live || voice.available)
        if let shownBar, shownBar == state { return }
        shownBar = state
        voiceItem.image = UIImage(systemName: state.live ? "waveform.circle.fill" : "waveform")
        voiceItem.tintColor = state.live ? Palette.accent : nil
        voiceItem.accessibilityLabel = state.live ? "Voice call" : "Talk to Codex"
        voiceItem.accessibilityIdentifier = state.live ? "voice-live" : "bottom-voice"
        voiceItem.menu = state.live ? nil : voiceMenu(app: app)
        var items: [UIBarButtonItem] = [settingsItem, .fixedSpace(0), sessionsList.navigationItem.searchBarPlacementBarButtonItem, .fixedSpace(0)]
        if state.voice { items += [voiceItem, .fixedSpace(0)] }
        items.append(composeItem)
        sessionsList.setToolbarItems(items, animated: sessionsList.viewIfLoaded?.window != nil)
    }

    func bottomBarFrame(in window: UIWindow) -> CGRect? {
        guard nav.topViewController === sessionsList, !nav.isToolbarHidden, nav.toolbar.window != nil
        else { return nil }
        return nav.toolbar.convert(nav.toolbar.bounds, to: window)
    }

    static func nav(_ root: UIViewController) -> UINavigationController {
        let nav = UINavigationController(rootViewController: root)
        nav.navigationBar.prefersLargeTitles = true
        nav.navigationBar.largeTitleTextAttributes = [.font: Fonts.ui(.sansSemibold, 30), .foregroundColor: Palette.text]
        nav.navigationBar.titleTextAttributes = [.font: Fonts.ui(.sansSemibold, 17), .foregroundColor: Palette.text]
        nav.navigationBar.tintColor = Palette.text
        return nav
    }

    func presentNewSession(prompt: String?, plain: Bool) {
        Feel.mark("new.tap")
        if presentedViewController != nil { dismiss(animated: false) }
        let vc = NewSessionViewController(app: app, prompt: prompt, plain: plain) { [weak self] chatId, handoff in
            guard let self else { return }
            self.openSession(chatId, handoff: handoff)
        }
        let nav = UINavigationController(rootViewController: vc)
        nav.modalPresentationStyle = .pageSheet
        if let sheet = nav.sheetPresentationController {
            sheet.detents = [.large()]
            sheet.prefersGrabberVisible = true
        }
        present(nav, animated: true)
    }

    func showSettings() {
        if presentedViewController != nil { dismiss(animated: false) }
        if nav.topViewController is MoreViewController { return }
        nav.popToRootViewController(animated: false)
        let more = MoreViewController(app: app)
        more.hidesBottomBarWhenPushed = true
        nav.pushViewController(more, animated: true)
    }

    func showSearch() {
        popToFrontPage()
        sessionsList.activateSearch()
    }

    func openSession(_ chatId: String, handoff: DraftHandoff?) {
        guard let handoff, let window = view.window else { return openSession(chatId) }
        guard let session = SessionViewController(app: app, chatId: chatId) else {
            return showSessionOpenError()
        }
        UIView.performWithoutAnimation {
            nav.popToRootViewController(animated: false)
            nav.pushViewController(session, animated: false)
            view.layoutIfNeeded()
            session.prepareArrival()
            presentedViewController?.view.endEditing(true)
            if let sheet = presentedViewController?.presentationController as? UISheetPresentationController {
                sheet.largestUndimmedDetentIdentifier = .large
            }
            presentedViewController?.presentationController?.containerView?.alpha = 0
        }
        DraftHandoffAnimator.run(handoff, into: session, window: window) { [weak self] in
            if self?.presentedViewController != nil { self?.dismiss(animated: false) }
        }
    }

    func popToFrontPage() {
        nav.popToRootViewController(animated: false)
    }

    func adoptSession(_ session: SessionViewController) {
        nav.popToRootViewController(animated: false)
        nav.pushViewController(session, animated: false)
    }

    func releaseSession() -> SessionViewController? {
        guard let session = nav.viewControllers.first(where: { ($0 as? SessionViewController)?.isCompanion == false }) as? SessionViewController else {
            return nil
        }
        session.relocating = true
        nav.popToRootViewController(animated: false)
        return session
    }

    func showSessionOpenError() {
        if presentedViewController != nil { dismiss(animated: false) }
        view.endEditing(true)
        popToFrontPage()
        view.layoutIfNeeded()
        Toast.show("Couldn't open session. Try again.", in: view.window)
    }

    func openSession(_ chatId: String) {
        guard let session = SessionViewController(app: app, chatId: chatId) else {
            return showSessionOpenError()
        }
        if presentedViewController != nil { dismiss(animated: true) }
        nav.popToRootViewController(animated: false)
        nav.pushViewController(session, animated: true)
    }
}

extension UIViewController {
    var mainShell: MainTabController? {
        var ancestor = parent
        while let current = ancestor {
            if let shell = current as? MainTabController { return shell }
            ancestor = current.parent
        }
        return nil
    }
}
