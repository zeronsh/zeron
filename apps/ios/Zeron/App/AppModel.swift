import Network
import Security
import UIKit

final class AppModel {
    struct FrontPage: Equatable {
        var folders: [FolderRowVM] = []
        var sessions: [SessionRowVM] = []
        var sectionSessions: [String: [SessionRowVM]] = [:]
        var projectGroups: [ProjectGroupVM] = []
    }

    struct ProjectGroupVM: Equatable {
        let id: String
        var name: String
        var sessions: [SessionRowVM]
    }

    var groupByProject: Bool {
        get { UserDefaults.standard.bool(forKey: "groupByProject") }
        set {
            guard newValue != groupByProject else { return }
            UserDefaults.standard.set(newValue, forKey: "groupByProject")
            observers.values.forEach { $0() }
        }
    }

    var activityOn: Bool {
        get { UserDefaults.standard.bool(forKey: ActivityList.Keys.on) }
        set {
            guard newValue != activityOn else { return }
            UserDefaults.standard.set(newValue, forKey: ActivityList.Keys.on)
            settingsChanged()
        }
    }

    var activityWorkingShelf: Bool {
        get { UserDefaults.standard.object(forKey: ActivityList.Keys.workingShelf) as? Bool ?? true }
        set {
            guard newValue != activityWorkingShelf else { return }
            UserDefaults.standard.set(newValue, forKey: ActivityList.Keys.workingShelf)
            settingsChanged()
        }
    }

    var activityArchiveAfter: Int {
        get { UserDefaults.standard.integer(forKey: ActivityList.Keys.archiveAfter) }
        set {
            guard newValue != activityArchiveAfter else { return }
            UserDefaults.standard.set(newValue, forKey: ActivityList.Keys.archiveAfter)
            settingsChanged()
        }
    }

    private func settingsChanged() {
        lastSweep = nil
        refreshWorkspace()
        observers.values.forEach { $0() }
    }

    var openChatIds = Set<String>()
    private var lastSweep: Date?
    private var sweptArchived: Set<String>?

    struct LiveCounts: Equatable {
        var working = 0
        var awaiting = 0
    }

    @MainActor lazy var voice = RemoteVoiceController(app: self)
    @MainActor lazy var terminals = TerminalStore(app: self)
    @MainActor lazy var cloud = CloudStore(app: self)
    private(set) var client: CoreClient?
    private(set) var frontPage = FrontPage()
    private(set) var archived: [SessionRowVM] = []
    private(set) var connectivity: Connectivity?
    private(set) var live = LiveCounts()
    private var rows: [String: SessionRow] = [:]
    private var rawProjects: [ProjectView] = []
    private var lastHosts: [HostOption] = []
    private var workspaceRevision: UInt64 = 0
    private var observers: [UUID: () -> Void] = [:]
    private var sessionObservers: [String: [UUID: () -> Void]] = [:]
    private var workspaceObservers: [UUID: () -> Void] = [:]
    private lazy var bridge = ListenerBridge(app: self)
    private var refreshScheduled = false
    private var clock: Timer?
    private let path = NWPathMonitor()
    private var pathShape: String?

    var onSignedIn: (() -> Void)?
    var onSignOut: (() -> Void)?
    var lastDraft: NewSessionDraft = {
        var d = !AppModel.persistsNewSession ? NewSessionDraft() : UserDefaults.standard.data(forKey: "newSessionDraft").flatMap { try? JSONDecoder().decode(NewSessionDraft.self, from: $0) } ?? NewSessionDraft()
        let args = ProcessInfo.processInfo.arguments
        if let i = args.firstIndex(of: "-harness"), i + 1 < args.count { d.harness = args[i + 1] }
        return d
    }() {
        didSet {
            guard Self.persistsNewSession else { return }
            UserDefaults.standard.set(try? JSONEncoder().encode(lastDraft), forKey: "newSessionDraft")
        }
    }

    private static let persistsNewSession = !ProcessInfo.processInfo.arguments.contains("-demo")
    private var volatileNewSessionText = ""

    var newSessionText: String {
        get { Self.persistsNewSession ? Drafts.load(Self.newSessionDraftKey) : volatileNewSessionText }
        set {
            if Self.persistsNewSession { Drafts.save(Self.newSessionDraftKey, newValue) } else { volatileNewSessionText = newValue }
        }
    }

    var newSessionImages: [StagedImage] = []

    private static let newSessionDraftKey = "new-session"

    var isSignedIn: Bool { client != nil }
    var isDemo: Bool { client?.isDemo() ?? false }

    /// What the localhost preview asks for its target and proxy port. The
    /// demo workspace has no direct connections; a debug build can stand one
    /// in (`-preview-fake`) to drive the screen.
    var previewResolver: PreviewResolver? {
        #if DEBUG
        if isDemo, let fake = PreviewResolver.fake(arguments: ProcessInfo.processInfo.arguments) { return fake }
        #endif
        return client.map(PreviewResolver.core)
    }

    init() {
        path.pathUpdateHandler = { [weak self] p in
            let shape = p.status == .satisfied
                ? p.availableInterfaces.map { "\($0.type)/\($0.name)" }.joined(separator: ",") + (p.isExpensive ? "!" : "")
                : ""
            DispatchQueue.main.async {
                guard let self else { return }
                #if DEBUG
                if ProcessInfo.processInfo.arguments.contains("-network-offline") {
                    self.client?.setNetworkOnline(online: false)
                    return
                }
                #endif
                self.client?.setNetworkOnline(online: p.status == .satisfied)
                if let last = self.pathShape, last != shape, !shape.isEmpty {
                    self.client?.networkPathChanged()
                }
                self.pathShape = shape
            }
        }
        path.start(queue: DispatchQueue(label: "sh.zeron.path"))
        let args = ProcessInfo.processInfo.arguments
        #if DEBUG
        if args.contains("-signedout") {
            Credentials.clearStored()
        }
        if let i = args.firstIndex(of: "-dev"), i + 2 < args.count {
            start(.dev(userId: args[i + 1], orgId: args[i + 2]))
            return
        }
        #endif
        if args.contains("-demo") {
            let i = args.firstIndex(of: "-activity")
            let on = i.map { $0 + 1 < args.count && args[$0 + 1] == "on" } ?? false
            UserDefaults.standard.set(on, forKey: ActivityList.Keys.on)
            for key in [ActivityList.Keys.workingShelf, ActivityList.Keys.archiveAfter, ActivityList.Keys.unarchived, ActivityList.Keys.openShelves] {
                UserDefaults.standard.removeObject(forKey: key)
            }
            if i != nil { UserDefaults.standard.removeObject(forKey: "collapsedSections") }
        }
        if args.contains("-demo") || args.contains("-route") && Credentials.stored() == nil {
            start(.demo(options: Self.demoOptions()))
        } else if let stored = Credentials.stored() {
            start(stored)
        }
    }

    static func demoOptions() -> DemoOptions {
        let args = ProcessInfo.processInfo.arguments
        let scale: TranscriptScale = args.contains("-huge") ? .huge : args.contains("-big") ? .big : .normal
        return DemoOptions(
            fixture: args.contains("-no-projects") ? .noProjects : args.contains("-ios-only") ? .iosOnly : .standard,
            transcriptScale: scale,
            streamSpeed: args.contains("-fast") ? .fast : .realistic,
            longReply: args.contains("-longreply")
        )
    }

    private static var coreDir: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("core", isDirectory: true)
    }

    private static func claimCoreDir(for credentials: Credentials) {
        let owner: String
        switch credentials {
        case let .workOs(userId, orgId, _), let .dev(userId, orgId): owner = "\(userId)/\(orgId)"
        case .demo: return
        }
        let marker = coreDir.appendingPathComponent(".owner")
        if (try? String(contentsOf: marker, encoding: .utf8)) != owner {
            try? FileManager.default.removeItem(at: coreDir)
        }
        try? FileManager.default.createDirectory(at: coreDir, withIntermediateDirectories: true)
        try? owner.write(to: marker, atomically: true, encoding: .utf8)
    }

    @discardableResult
    private func start(_ credentials: Credentials) -> Bool {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let dir = credentials.isDemo ? support.appendingPathComponent("demo", isDirectory: true) : Self.coreDir
        if !credentials.isDemo { Self.claimCoreDir(for: credentials) }
        if credentials.isDemo, ProcessInfo.processInfo.arguments.contains("-fresh-demo") {
            try? FileManager.default.removeItem(at: dir)
        }
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let config = CoreConfig(
            edgeUrl: Self.edgeURL,
            dataDir: dir.path,
            deviceId: Self.deviceId,
            deviceName: UIDevice.current.name,
            platform: "ios",
            appVersion: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0",
            relayLayer: Self.runsRelayLayer
        )
        do {
            client = try CoreClient(config: config, credentials: credentials, listener: bridge)
            if case .workOs = credentials { Credentials.store(credentials) }
            refreshWorkspace()
            client?.preloadSessions()
            backfillProfile()
            clock?.invalidate()
            clock = Timer.scheduledTimer(withTimeInterval: 30, repeats: true) { [weak self] _ in self?.refreshWorkspace() }
            return true
        } catch {
            NSLog("core start failed: \(error)")
            client = nil
            return false
        }
    }

    static var runsRelayLayer: Bool {
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains("-no-relay-layer") { return false }
        #endif
        return true
    }

    static var edgeURL: String {
        #if DEBUG
        if let edge = Endpoints.debugOverride("-edge", key: "debugEdgeURL") { return edge }
        #endif
        return Endpoints.edgeURL.absoluteString
    }

    static var deviceId: String {
        if let id = UserDefaults.standard.string(forKey: "deviceId") { return id }
        let id = "ios-" + UUID().uuidString.lowercased().prefix(8)
        UserDefaults.standard.set(id, forKey: "deviceId")
        return id
    }

    func signIn(code: String, chooseOrg: @escaping ([AuthOrg]) async -> AuthOrg?) async throws {
        let edge = Self.edgeURL
        let exchange = try await authExchangeCode(edgeUrl: edge, code: code)
        let orgs = try await authListOrgs(edgeUrl: edge, accessToken: exchange.tokens.accessToken)
        guard !orgs.isEmpty else { throw CoreError.Auth(message: "This account isn't in an organization yet.") }
        guard let org = orgs.count == 1 ? orgs[0] : await chooseOrg(orgs) else { return }
        let tokens = try await authRefresh(edgeUrl: edge, refreshToken: exchange.tokens.refreshToken, organizationId: org.organizationId)
        let user = exchange.user
        let name = [user.firstName, user.lastName].compactMap { $0?.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }.joined(separator: " ")
        AccountProfile(name: name.nonEmpty, email: user.email, orgName: org.name).save()
        let started = await MainActor.run { start(.workOs(userId: exchange.user.id, orgId: org.organizationId, tokens: tokens)) }
        guard started else { throw CoreError.Auth(message: "Couldn't open your workspace. Try signing in again.") }
        await MainActor.run { onSignedIn?() }
    }

    @MainActor func signOut() {
        voice.stop()
        forgetOnSignOut = true
        onSignOut?()
    }

    private var forgetOnSignOut = false

    @MainActor func signOutLocally() {
        voice.stop()
        terminals.signOut()
        endDeliveryBackgroundTask()
        lastDeliveryActivity = .distantPast
        client?.shutdown()
        client = nil
        Credentials.clearStored()
        AccountProfile.clear()
        clock?.invalidate()
        if forgetOnSignOut { try? FileManager.default.removeItem(at: Self.coreDir) }
        cloud.reset()
        forgetOnSignOut = false
        frontPage = FrontPage()
        archived = []
        rows = [:]
        rawProjects = []
        lastHosts = []
        connectivity = nil
        live = LiveCounts()
        workspaceRevision = 0
        lastDraft = NewSessionDraft()
        newSessionText = ""
        newSessionImages = []
    }

    private var lastDeliveryActivity = Date.distantPast

    func noteDeliveryActivity() { lastDeliveryActivity = Date() }

    private var deliveryBackgroundTask: UIBackgroundTaskIdentifier = .invalid
    private var deliveryBackgroundDeadline: DispatchWorkItem?

    private func endDeliveryBackgroundTask() {
        deliveryBackgroundDeadline?.cancel()
        deliveryBackgroundDeadline = nil
        guard deliveryBackgroundTask != .invalid else { return }
        UIApplication.shared.endBackgroundTask(deliveryBackgroundTask)
        deliveryBackgroundTask = .invalid
    }

    func didEnterBackground() {
        endDeliveryBackgroundTask()
        if client != nil, !isDemo,
           Date().timeIntervalSince(lastDeliveryActivity) < 120 || rows.values.contains(where: { $0.sendState == .sending || $0.sendState == .queued }) {
            deliveryBackgroundTask = UIApplication.shared.beginBackgroundTask(withName: "Finish message delivery") { [weak self] in
                self?.endDeliveryBackgroundTask()
            }
            let deadline = DispatchWorkItem { [weak self] in self?.endDeliveryBackgroundTask() }
            deliveryBackgroundDeadline = deadline
            DispatchQueue.main.asyncAfter(deadline: .now() + 25, execute: deadline)
        }
        client?.onBackground()
    }
    func willEnterForeground() {
        endDeliveryBackgroundTask()
        client?.onForeground()
        refreshWorkspace()
    }

    func refresh(minimum: TimeInterval = 0.6, maximum: TimeInterval = 3, completion: @escaping () -> Void) {
        let started = Date()
        var finished = false
        var token: AnyObject?
        let finish = {
            guard !finished else { return }
            finished = true
            token = nil
            let wait = max(0, minimum - Date().timeIntervalSince(started))
            DispatchQueue.main.asyncAfter(deadline: .now() + wait, execute: completion)
        }
        token = observe { [weak self] in
            if let state = self?.connectivity?.state, state == .reconnecting || state == .offline { return }
            finish()
        }
        client?.onForeground()
        refreshWorkspace()
        DispatchQueue.main.asyncAfter(deadline: .now() + maximum) {
            finish()
            _ = token
        }
    }

    @discardableResult
    func observe(_ handler: @escaping () -> Void) -> AnyObject {
        let id = UUID()
        observers[id] = handler
        return Token { [weak self] in self?.observers[id] = nil }
    }

    func observeWorkspace(_ handler: @escaping () -> Void) -> AnyObject {
        let id = UUID()
        workspaceObservers[id] = handler
        return Token { [weak self] in self?.workspaceObservers[id] = nil }
    }

    func observeSession(_ chatId: String, _ handler: @escaping () -> Void) -> AnyObject {
        let id = UUID()
        sessionObservers[chatId, default: [:]][id] = handler
        return Token { [weak self] in self?.sessionObservers[chatId]?[id] = nil }
    }

    fileprivate final class Token {
        let cancel: () -> Void
        init(cancel: @escaping () -> Void) { self.cancel = cancel }
        deinit { cancel() }
    }

    fileprivate func handle(_ event: ClientEvent) {
        switch event {
        case .workspaceChanged:
            scheduleRefresh()
        case let .sessionChanged(chatId, _), let .composerChanged(chatId, _):
            sessionObservers[chatId]?.values.forEach { $0() }
        case let .connectivityChanged(c):
            connectivity = c
            observers.values.forEach { $0() }
        case let .authRefreshed(tokens):
            Credentials.updateTokens(tokens)
        case .authExpired:
            onSignOut?()
        }
    }

    private func scheduleRefresh() {
        guard !refreshScheduled else { return }
        refreshScheduled = true
        DispatchQueue.main.async { [weak self] in
            self?.refreshScheduled = false
            self?.refreshWorkspace()
        }
    }

    func workspaceDidChange() { refreshWorkspace() }

    private func refreshWorkspace() {
        guard let client else { return }
        let ws = client.workspace()
        workspaceRevision = ws.revision
        var all: [String: SessionRow] = [:]
        func vm(_ r: SessionRow) -> SessionRowVM {
            all[r.id] = r
            return Self.vm(r)
        }
        var page = FrontPage()
        let pinned = ws.front.pinned.map(vm)
        if !pinned.isEmpty {
            page.folders.append(FolderRowVM(id: "pinned", name: "Pinned", count: pinned.count, symbol: "pin"))
        }
        page.sectionSessions["pinned"] = pinned
        for s in ws.front.sections {
            let list = s.sessions.map(vm)
            page.folders.append(FolderRowVM(id: s.id, name: s.name, count: list.count, symbol: "folder"))
            page.sectionSessions[s.id] = list
        }
        page.sessions = ws.front.recent.map(vm)
        page.projectGroups = Self.projectGroups(ws.front.recent, page.sessions, projects: ws.projects)
        rawProjects = ws.projects
        for p in ws.projects {
            for r in p.sessions where all[r.id] == nil { all[r.id] = r }
        }
        let archivedVMs = ws.archived.map(vm)
        var counts = LiveCounts()
        var seen = Set<String>()
        for row in page.sessions + page.sectionSessions.values.flatMap({ $0 }) where seen.insert(row.id).inserted {
            if row.status == .working { counts.working += 1 }
            if row.status == .awaiting { counts.awaiting += 1 }
        }
        let rowsChanged = all.count != rows.count || all.contains { rows[$0.key]?.revision != $0.value.revision }
        rows = all
        let hosts = hostOptions
        let changed = rowsChanged || page != frontPage || archivedVMs != archived || counts != live || hosts != lastHosts
        lastHosts = hosts
        live = counts
        if !freshSideChats.isEmpty { sweepFreshSideChats() }
        frontPage = page
        archived = archivedVMs
        if changed { observers.values.forEach { $0() } }
        workspaceObservers.values.forEach { $0() }
        sweepIdle(pinsReady: ws.pinsReady)
    }

    private func sweepIdle(pinsReady: Bool, now: Date = Date()) {
        if let last = lastSweep, now.timeIntervalSince(last) < 60 { return }
        guard pinsReady else { return }
        lastSweep = now
        let active = frontPage.sessions + frontPage.sectionSessions.values.flatMap { $0 }
        let archivedNow = Set(archived.map(\.id))
        var back = UserDefaults.standard.dictionary(forKey: ActivityList.Keys.unarchived) as? [String: Double] ?? [:]
        let was = sweptArchived
        sweptArchived = archivedNow
        let here = Set(active.map(\.id))
        var changed = false
        if let was {
            for id in here where was.contains(id) {
                back[id] = now.timeIntervalSince1970
                changed = true
            }
        }
        for id in back.keys where !here.contains(id) {
            back[id] = nil
            changed = true
        }
        if changed { UserDefaults.standard.set(back, forKey: ActivityList.Keys.unarchived) }
        guard was != nil, activityOn, activityArchiveAfter > 0 else { return }
        let cutoff = now.addingTimeInterval(-Double(activityArchiveAfter) * 86_400)
        var seen = Set<String>()
        for vm in active where seen.insert(vm.id).inserted {
            let idleSince = max(vm.lastActivity, back[vm.id].map { Date(timeIntervalSince1970: $0) } ?? .distantPast)
            if ActivityList.archivesWhenIdle(vm, open: openChatIds.contains(vm.id)), idleSince < cutoff {
                attempt("auto-archive") { try client?.archiveSession(chatId: vm.id) }
            }
        }
    }

    private static func projectGroups(_ rows: [SessionRow], _ vms: [SessionRowVM], projects: [ProjectView]) -> [ProjectGroupVM] {
        let byId = Dictionary(projects.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        var groups: [ProjectGroupVM] = []
        var index: [String: Int] = [:]
        for (row, vm) in zip(rows, vms) {
            let id: String
            let name: String
            if let ref = row.project {
                let project = byId[ref.id]
                id = "project:" + (project?.groupKey ?? ref.id)
                name = project?.groupName ?? ref.name
            } else {
                id = "home:" + row.deviceId
                name = row.deviceName.map { "Home · \($0)" } ?? "Home"
            }
            if let i = index[id] {
                groups[i].sessions.append(vm)
            } else {
                index[id] = groups.count
                groups.append(ProjectGroupVM(id: id, name: name, sessions: [vm]))
            }
        }
        return groups
    }

    static func status(_ i: ChatIndicator) -> SessionRowVM.Status {
        switch i {
        case .working, .waiting: .working
        case .awaitingInput: .awaiting
        case .errored: .errored
        case .completed: .completed
        case .idle: .idle
        }
    }

    static func vm(_ r: SessionRow) -> SessionRowVM {
        SessionRowVM(
            id: r.id,
            title: r.title,
            projectName: r.project?.name ?? r.deviceName ?? "No project",
            hasProject: r.project != nil,
            colorIndex: Int(r.project?.colorIndex ?? projectColorIndex(spacePath: "home")),
            harness: r.harness,
            branch: r.branch,
            pr: r.pullRequest.map { pr in
                switch pr.state {
                case .open: .open
                case .merged: .merged
                case .closed: .closed
                }
            },
            prNumber: r.pullRequest?.number,
            status: status(r.indicator),
            timeLabel: r.timeLabel,
            unseen: r.unseen,
            pinned: r.pinned,
            sendFailed: r.sendState == .failed,
            waiting: r.indicator == .waiting,
            canStopWaiting: r.waitsOnProcess,
            waitingOn: r.waitingOn.first,
            waitingMore: max(0, r.waitingOn.count - 1),
            sleepUntil: r.sleepUntilMs.map { Date(timeIntervalSince1970: TimeInterval($0) / 1000) },
            wokeAt: r.wokeAtMs.map { Date(timeIntervalSince1970: TimeInterval($0) / 1000) },
            lastActivity: Date(timeIntervalSince1970: TimeInterval(r.lastActivityMs) / 1000)
        )
    }

    func session(_ id: String) -> SessionRowVM? {
        rows[id].map(Self.vm) ?? client?.sessionRow(chatId: id).map(Self.vm)
    }

    func row(_ id: String) -> SessionRow? {
        rows[id] ?? client?.sessionRow(chatId: id)
    }

    func sessions(inFolder id: String) -> [SessionRowVM] {
        id == "archived" ? archived : frontPage.sectionSessions[id] ?? []
    }

    func search(_ query: String) -> [SessionRowVM] {
        let q = query.trimmingCharacters(in: .whitespaces)
        guard let client, !q.isEmpty else { return frontPage.sessions }
        return client.search(query: q, limit: 60).map { Self.vm($0.session) }
    }


    private func attempt(_ what: String, _ body: () throws -> Void) {
        do { try body() } catch { NSLog("\(what) failed: \(error)") }
    }

    func setPinned(_ id: String, _ pinned: Bool) {
        attempt("pin") { pinned ? try client?.pinSession(chatId: id) : try client?.unpinSession(chatId: id) }
    }

    func archive(_ id: String) {
        attempt("archive") { try client?.archiveSession(chatId: id) }
        let window = UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first
        Toast.show("Archived", action: "Undo", in: window) { [weak self] in self?.unarchive(id) }
    }
    func unarchive(_ id: String) { attempt("unarchive") { try client?.unarchiveSession(chatId: id) } }

    func sleep(_ id: String, until: Date) {
        do {
            try client?.sleepSession(chatId: id, untilMs: Int64((until.timeIntervalSince1970 * 1000).rounded()))
        } catch {
            NSLog("sleep failed: \(error)")
            Self.toast("Couldn't put this chat to sleep")
        }
    }

    func wake(_ id: String) {
        do {
            try client?.sleepSession(chatId: id, untilMs: nil)
        } catch {
            NSLog("wake failed: \(error)")
            Self.toast("Couldn't wake this chat")
        }
    }

    func stopWaiting(_ id: String) {
        guard let client else { return }
        Task { @MainActor in
            do {
                _ = try await client.stopWaiting(chatId: id)
            } catch {
                NSLog("stop waiting failed: \(error)")
                Self.toast("Couldn't stop waiting")
            }
        }
    }

    private static func toast(_ text: String) {
        let window = UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first
        Toast.show(text, in: window)
    }
    func delete(_ id: String) { attempt("delete") { try client?.deleteSession(chatId: id) } }
    func move(_ id: String, toSection section: String?) { attempt("assign") { try client?.assignSection(chatId: id, sectionId: section) } }
    func movePin(_ id: String, after: String?, before: String?) {
        attempt("move pin") { try client?.movePin(chatId: id, after: after, before: before) }
    }
    func pin(_ id: String, after: String?, before: String?) {
        attempt("pin") { try client?.pinSessionAt(chatId: id, after: after, before: before) }
    }
    func place(_ id: String, inSection section: String, after: String?, before: String?) {
        attempt("assign") { try client?.placeSession(chatId: id, sectionId: section, after: after, before: before) }
    }
    func renameSection(_ id: String, _ name: String) { attempt("rename section") { try client?.renameSection(sectionId: id, name: name) } }
    func deleteSection(_ id: String) { attempt("delete section") { try client?.deleteSection(sectionId: id) } }
    func createSection(_ name: String) { attempt("section") { _ = try client?.createSection(name: name) } }
    func rename(_ id: String, _ title: String) { attempt("rename") { try client?.renameSession(chatId: id, title: title) } }
    func markSeen(_ id: String) { attempt("seen") { try client?.markSeen(chatId: id) } }

    func sessionSource(_ chatId: String) -> SessionSource? {
        guard let client else { return nil }
        do {
            let handle = try client.openSession(chatId: chatId)
            return CoreSessionSource(app: self, client: client, handle: handle, chatId: chatId)
        } catch {
            NSLog("open session failed: \(error)")
            return nil
        }
    }

    func sideChats(of chatId: String) -> [SessionRowVM] {
        (client?.childSessions(parentId: chatId) ?? []).filter { !$0.archived && !$0.delegated }.map(Self.vm)
    }

    func sessionSubagents(_ chatId: String) -> [SubagentRow] {
        guard let client, !chatId.contains("--sub--") else { return [] }
        return (client.session(chatId: chatId) ?? (try? client.openSession(chatId: chatId)))?.subagents() ?? []
    }

    private(set) var freshSideChats = Set(UserDefaults.standard.stringArray(forKey: "freshSideChats") ?? []) {
        didSet { UserDefaults.standard.set(Array(freshSideChats), forKey: "freshSideChats") }
    }

    func forgetFreshSideChat(_ id: String) {
        freshSideChats.remove(id)
    }

    private func sweepFreshSideChats() {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        for id in freshSideChats {
            guard let row = rows[id] ?? client?.sessionRow(chatId: id) else { continue }
            if row.preview != nil {
                freshSideChats.remove(id)
            } else if SessionViewController.live(id) == nil, now - row.createdAtMs > 60_000 {
                freshSideChats.remove(id)
                delete(id)
            }
        }
    }

    func createSideChat(parentId: String) -> String? {
        do {
            let id = try client?.createSideChat(parentId: parentId)
            if let id { freshSideChats.insert(id) }
            refreshWorkspace()
            return id
        } catch {
            NSLog("side chat failed: \(error)")
            return nil
        }
    }

    func forkSideChat(sourceId: String) async throws -> String {
        guard let client else { throw CoreError.Closed }
        let id = try await client.forkSideChat(sourceId: sourceId)
        await MainActor.run { refreshWorkspace() }
        return id
    }

    var accountName: String {
        if isDemo { return "Demo" }
        guard client != nil else { return "Signed out" }
        let p = AccountProfile.load()
        return p.name ?? p.email ?? "Signed in"
    }

    var accountDetail: String {
        if isDemo { return "Offline demo workspace" }
        let p = AccountProfile.load()
        return [p.name != nil ? p.email : nil, p.orgName].compactMap { $0 }.joined(separator: " · ").nonEmpty ?? "Zeron account"
    }

    private func backfillProfile() {
        guard case let .workOs(_, orgId, tokens)? = Credentials.stored(), AccountProfile.load().orgName == nil else { return }
        let edge = Self.edgeURL
        Task { @MainActor [weak self] in
            guard let orgs = try? await authListOrgs(edgeUrl: edge, accessToken: tokens.accessToken),
                  let org = orgs.first(where: { $0.organizationId == orgId })
            else { return }
            var p = AccountProfile.load()
            p.orgName = org.name
            p.save()
            self?.observers.values.forEach { $0() }
        }
    }

    @MainActor var projectOptions: [ProjectOption] {
        rawProjects.filter { !$0.isCloud || isDemo || cloud.available }.map { ProjectOption(id: $0.id, name: $0.name, path: $0.path, device: $0.deviceId, deviceName: $0.deviceName ?? deviceName($0.deviceId), online: $0.deviceOnline, git: $0.gitDetected, groupKey: $0.groupKey, groupName: $0.groupName, colorIndex: Int($0.colorIndex), isCloud: $0.isCloud, githubRepo: $0.githubRepo) }
    }

    var hostOptions: [HostOption] {
        (client?.executionDevices() ?? []).map { HostOption(id: $0.id, name: $0.name, online: $0.online) }
    }

    func deviceName(_ id: String) -> String {
        client?.devices().first { $0.id == id }?.name ?? "Unknown device"
    }

    func models(for deviceId: String) async -> [ModelChoice] {
        guard let client else { return [] }
        let harnesses = (try? await client.listHarnesses(deviceId: deviceId)) ?? fallbackHarnesses()
        var out: [ModelChoice] = []
        for h in harnesses where h.offered {
            let models = (try? await client.listModels(deviceId: deviceId, harness: h.id)) ?? fallbackModels(harness: h.id)
            out += models.map { ModelChoice(harness: h.id, harnessLabel: h.label, id: $0.id, label: $0.label, efforts: $0.reasoningLevels, detail: $0.description) }
        }
        return out
    }

    private var unsentCloudChat: (key: String, chatId: String)?

    static let cloudHarnesses = [
        "claude-code", "codex", "cursor", "devin", "grok", "hermes", "fx", "pi", "opencode", "antigravity", "muse",
    ]

    func cloudModels() async -> [ModelChoice] {
        guard let client else { return [] }
        let lists = await withTaskGroup(of: (Int, [ModelChoice]).self) { group in
            for (i, h) in Self.cloudHarnesses.enumerated() {
                group.addTask {
                    let label = HarnessNames.label(h)
                    let models = await client.cloudModels(harness: h).map { ModelChoice(harness: h, harnessLabel: label, id: $0.id, label: $0.label, efforts: $0.reasoningLevels, detail: $0.description) }
                    return (i, models)
                }
            }
            var byIndex: [Int: [ModelChoice]] = [:]
            for await (i, models) in group { byIndex[i] = models }
            return byIndex
        }
        return Self.cloudHarnesses.indices.flatMap { lists[$0] ?? [] }
    }

    func listFolders(deviceId: String, path: String?) async -> FolderListing? {
        try? await client?.listFolders(deviceId: deviceId, path: path)
    }

    @MainActor
    func createProject(deviceId: String, path: String, gitDetected: Bool) async -> String? {
        guard let client else { return nil }
        do {
            let id = try await client.createProject(deviceId: deviceId, path: path, gitDetected: gitDetected)
            refreshWorkspace()
            return id
        } catch {
            NSLog("create project failed: \(error)")
            return nil
        }
    }

    func searchFiles(deviceId: String, spaceId: String, query: String) async -> [FileMatch] {
        guard let client else { return [] }
        return (try? await client.searchFiles(deviceId: deviceId, chatId: nil, spaceId: spaceId, query: query)) ?? []
    }

    func refs(projectId: String) async -> [String] {
        guard let client, let p = rawProjects.first(where: { $0.id == projectId }) else { return [] }
        let refs = (try? await client.listRefs(deviceId: p.deviceId, repoPath: p.path)) ?? []
        return refs.sorted { $0.current && !$1.current }.map(\.name)
    }

    @MainActor
    func createCloudSession(draft: NewSessionDraft, text: String, images: [StagedImage]) async throws -> String {
        guard let client, let spaceId = draft.projectId else { throw CoreError.Closed }
        let config = ChatConfig(harness: draft.harness, model: draft.model, reasoning: draft.effort, modelOptions: [:], sandbox: .workspaceWrite)
        let chatId: String
        let key = "\(spaceId)|\(draft.branch ?? "")|\(draft.harness)|\(draft.model ?? "")"
        if let unsent = unsentCloudChat, unsent.key == key, client.sessionRow(chatId: unsent.chatId) != nil {
            chatId = unsent.chatId
        } else {
            chatId = try await client.createCloudSession(spaceId: spaceId, config: config, branch: draft.branch, title: nil)
            unsentCloudChat = (key, chatId)
        }
        let handle = try client.openSession(chatId: chatId)
        _ = try handle.send(request: SendRequest(text: text, attachments: images.map(\.outgoing), worktree: nil, busy: .queue))
        unsentCloudChat = nil
        noteDeliveryActivity()
        refreshWorkspace()
        return chatId
    }

    func cloudBranches(repo: String) async -> [String] {
        (try? await client?.githubBranches(repo: repo)) ?? []
    }

    static func worktreeSpec(draft: NewSessionDraft, project: ProjectView?) -> WorktreeSpec? {
        guard draft.worktree, let project, project.gitDetected else { return nil }
        return WorktreeSpec(repoPath: project.path, base: draft.branch ?? "HEAD", spaceId: project.id)
    }

    func createSession(draft: NewSessionDraft, text: String, images: [StagedImage]) -> String? {
        guard let client else { return nil }
        let target: SessionTarget
        if let p = draft.projectId {
            target = .project(spaceId: p)
        } else if let h = draft.hostId {
            target = .projectless(deviceId: h)
        } else {
            return nil
        }
        let config = ChatConfig(harness: draft.harness, model: draft.model, reasoning: draft.effort, modelOptions: [:], sandbox: .workspaceWrite)
        do {
            let worktree = Self.worktreeSpec(draft: draft, project: rawProjects.first { $0.id == draft.projectId })
            let chatId = try client.createSession(newSession: NewSession(target: target, config: config, branch: worktree == nil ? draft.branch : nil, cwd: nil, title: nil))
            let handle = try client.openSession(chatId: chatId)
            _ = try handle.send(request: SendRequest(text: text, attachments: images.map(\.outgoing), worktree: worktree, busy: .queue))
            noteDeliveryActivity()
            refreshWorkspace()
            return chatId
        } catch {
            NSLog("create session failed: \(error)")
            return nil
        }
    }
}

extension StagedImage {
    var outgoing: OutgoingAttachment { OutgoingAttachment(name: name, mimeType: "image/jpeg", data: data) }
}

private final class ListenerBridge: ClientListener, @unchecked Sendable {
    weak var app: AppModel?

    init(app: AppModel) { self.app = app }

    func onEvent(event: ClientEvent) {
        DispatchQueue.main.async { [weak self] in self?.app?.handle(event) }
    }
}

extension Credentials {
    var isDemo: Bool {
        if case .demo = self { return true }
        return false
    }

    private static let service = "sh.zeron.ios"
    private static let account = "credentials"

    static func stored() -> Credentials? {
        guard let data = Keychain.load(service: service, account: account),
              let dict = try? JSONSerialization.jsonObject(with: data) as? [String: String]
        else { return nil }
        switch dict["kind"] {
        case "workos":
            guard let u = dict["userId"], let o = dict["orgId"], let a = dict["access"], let r = dict["refresh"] else { return nil }
            return .workOs(userId: u, orgId: o, tokens: AuthTokens(accessToken: a, refreshToken: r))
        case "dev":
            guard let u = dict["userId"], let o = dict["orgId"] else { return nil }
            return .dev(userId: u, orgId: o)
        default:
            return nil
        }
    }

    static func store(_ c: Credentials) {
        var dict: [String: String] = [:]
        switch c {
        case let .workOs(userId, orgId, tokens):
            dict = ["kind": "workos", "userId": userId, "orgId": orgId, "access": tokens.accessToken, "refresh": tokens.refreshToken]
        case let .dev(userId, orgId):
            dict = ["kind": "dev", "userId": userId, "orgId": orgId]
        case .demo:
            return
        }
        if let data = try? JSONSerialization.data(withJSONObject: dict) {
            Keychain.save(data, service: service, account: account)
        }
    }

    static func updateTokens(_ tokens: AuthTokens) {
        guard case let .workOs(userId, orgId, _) = stored() else { return }
        store(.workOs(userId: userId, orgId: orgId, tokens: tokens))
    }

    static func clearStored() {
        Keychain.delete(service: service, account: account)
    }
}

enum Keychain {
    static func save(_ data: Data, service: String, account: String) {
        delete(service: service, account: account)
        let q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlock,
        ]
        SecItemAdd(q as CFDictionary, nil)
    }

    static func load(service: String, account: String) -> Data? {
        let q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var out: AnyObject?
        return SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess ? out as? Data : nil
    }

    static func delete(service: String, account: String) {
        let q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        SecItemDelete(q as CFDictionary)
    }
}

struct AccountProfile: Codable {
    var name: String?
    var email: String?
    var orgName: String?

    private static let service = "sh.zeron.ios"
    private static let account = "profile"

    static func load() -> AccountProfile {
        Keychain.load(service: service, account: account).flatMap { try? JSONDecoder().decode(AccountProfile.self, from: $0) } ?? AccountProfile()
    }

    func save() {
        if let data = try? JSONEncoder().encode(self) { Keychain.save(data, service: Self.service, account: Self.account) }
    }

    static func clear() {
        Keychain.delete(service: service, account: account)
    }
}

extension String {
    var nonEmpty: String? { isEmpty ? nil : self }
}
