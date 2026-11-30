import SafariServices
import UIKit

enum MathSettings {
    static let didChange = Notification.Name("ZeronMathSettingsChanged")

    static var render: Bool {
        get { UserDefaults.standard.object(forKey: "mathRender") as? Bool ?? true }
        set {
            UserDefaults.standard.set(newValue, forKey: "mathRender")
            NotificationCenter.default.post(name: didChange, object: nil)
        }
    }

    static var face: MathFace {
        get {
            let stored = UserDefaults.standard.string(forKey: "mathFont")
            return allFaces.first { key($0) == stored } ?? .fira
        }
        set {
            UserDefaults.standard.set(key(newValue), forKey: "mathFont")
            NotificationCenter.default.post(name: didChange, object: nil)
        }
    }

    static let allFaces: [MathFace] = [.fira, .stixTwo, .computerModern, .libertinus, .pagella, .euler]

    private static func key(_ f: MathFace) -> String {
        switch f {
        case .fira: "fira"
        case .stixTwo: "stixTwo"
        case .computerModern: "computerModern"
        case .libertinus: "libertinus"
        case .pagella: "pagella"
        case .euler: "euler"
        }
    }

    static var size: Int {
        get { UserDefaults.standard.object(forKey: "mathSize") as? Int ?? 100 }
        set {
            UserDefaults.standard.set(newValue, forKey: "mathSize")
            NotificationCenter.default.post(name: didChange, object: nil)
        }
    }

    static let allSizes = [90, 100, 110, 120, 135, 150]

    static func label(_ f: MathFace) -> String {
        switch f {
        case .fira: "Fira Math"
        case .stixTwo: "STIX Two"
        case .computerModern: "Computer Modern"
        case .libertinus: "Libertinus"
        case .pagella: "Palatino"
        case .euler: "Euler"
        }
    }

    static func detail(_ f: MathFace) -> String {
        switch f {
        case .fira: "A sans that sits beside the interface font."
        case .stixTwo: "A serif with the Times-like TeX look."
        case .computerModern: "The classic LaTeX look."
        case .libertinus: "A warm book serif."
        case .pagella: "TeX Gyre Pagella, a Palatino serif."
        case .euler: "Zapf's upright, hand-drawn math."
        }
    }

    static func apply(to engine: TranscriptView) {
        engine.setMath(enabled: render, face: face, sizePercent: UInt16(clamping: size))
    }
}

final class TranscriptListView: UIScrollView, RowViewDelegate, UIScrollViewDelegate {
    let engine: TranscriptView
    let fonts = StyleFonts()
    private(set) var current: LayoutFrame?
    private var visible: [UInt64: RowView] = [:]
    private var pool: [RowView] = []
    private var cache: [ModelKey: RowModel] = [:]
    private var visuals: [String: VisualView] = [:]
    private var memoryObserver: NSObjectProtocol?
    private var mathObserver: NSObjectProtocol?

    deinit {
        if let memoryObserver { NotificationCenter.default.removeObserver(memoryObserver) }
        if let mathObserver { NotificationCenter.default.removeObserver(mathObserver) }
    }
    private var cacheOrder: [ModelKey] = []
    private var knownKeys = Set<UInt64>()
    private var inflight = Set<ModelKey>()
    private let prefetchQueue = DispatchQueue(label: "sh.zeron.transcript.prefetch", qos: .userInitiated)

    var overscan: CGFloat = 700

    var uploadProgress: Double? {
        didSet {
            guard uploadProgress != oldValue else { return }
            for v in visible.values { v.uploadProgress = uploadProgress }
        }
    }

    private(set) var following = true
    var onFollowChange: ((Bool) -> Void)?
    var onAction: ((String) -> Void)?
    var onSubagent: ((String, String, Bool) -> Void)?
    /// A chat link was tapped (the chat's id). The screen opens it or says
    /// why it can't (`openLinkedChat`); unset ⇒ nothing happens.
    var onOpenChat: ((String) -> Void)?
    /// A file link was tapped. The screen opens the viewer on its chat's
    /// computer (`presentFile`); unset ⇒ nothing happens.
    var onOpenFile: ((FileLink) -> Void)?
    /// A localhost link was tapped (its port, the URL as written): the page
    /// of the computer running this transcript's chat, opened in the preview
    /// screen. Unset ⇒ nothing happens; never the phone's own localhost.
    var onOpenLocalhost: ((UInt16, String) -> Void)?
    var onDistanceFromBottom: ((CGFloat) -> Void)?
    var imageLoader: ((String, UIImageView) -> Void)?
    var imageFetcher: ((String) async -> UIImage?)?

    private struct OwnTurn {
        var key: UInt64?
        var before: Set<UInt64>
    }
    private var ownTurn: OwnTurn?
    private var runwayHeight: CGFloat?
    private static let glideRetain: Double = 0.85

    private func recentUserKeys() -> Set<UInt64> {
        var keys = Set<UInt64>()
        if let frame = current {
            let n = frame.rowCount()
            for i in stride(from: Int(n) - 1, through: max(0, Int(n) - 24), by: -1) {
                if let p = frame.placement(index: UInt32(i)), p.kind == .user { keys.insert(p.key) }
            }
        }
        return keys
    }

    func beginOwnTurn() {
        queuedTurn = nil
        ownTurn = OwnTurn(key: nil, before: recentUserKeys())
        setFollowing(true)
    }

    func expectQueuedTurn() {
        if queuedTurn == nil { queuedTurn = recentUserKeys() }
    }
    private var queuedTurn: Set<UInt64>?

    private func contentHeight(for frame: LayoutFrame) -> CGFloat {
        let natural = CGFloat(frame.totalHeight())
        if let before = queuedTurn {
            let n = Int(frame.rowCount())
            for i in stride(from: n - 1, through: max(0, n - 12), by: -1) {
                if let p = frame.placement(index: UInt32(i)), p.kind == .user, !before.contains(p.key) {
                    queuedTurn = nil
                    ownTurn = OwnTurn(key: p.key, before: before)
                    setFollowing(true)
                    break
                }
            }
        }
        guard var turn = ownTurn else {
            runwayHeight = nil
            return natural
        }
        if turn.key == nil {
            let n = Int(frame.rowCount())
            for i in stride(from: n - 1, through: max(0, n - 12), by: -1) {
                if let p = frame.placement(index: UInt32(i)), p.kind == .user, !turn.before.contains(p.key) {
                    turn.key = p.key
                    break
                }
            }
            ownTurn = turn
        }
        guard let key = turn.key, let i = frame.indexOf(key: key), let p = frame.placement(index: i) else {
            return max(natural, runwayHeight ?? 0)
        }
        let hold = CGFloat(p.y) - adjustedContentInset.top
        let minimum = hold + bounds.height - adjustedContentInset.bottom
        if natural >= minimum - 0.5 {
            runwayHeight = nil
            return natural
        }
        runwayHeight = minimum
        return minimum
    }

    override var contentInset: UIEdgeInsets {
        didSet { if contentInset != oldValue { refreshRunway() } }
    }

    private func refreshRunway() {
        guard ownTurn != nil, let frame = current else { return }
        let height = contentHeight(for: frame)
        if abs(contentSize.height - height) > 0.5 {
            contentSize = CGSize(width: layoutWidth, height: height)
            if following, !isTracking { startSpring() }
        }
    }

    private var pendingFold: UInt64?
    private var frameAnimation: UIViewPropertyAnimator?

    private var spring: CADisplayLink?
    private var lastSpringTick: CFTimeInterval = 0
    private var viewportWidth: CGFloat = 0
    private var textScale: CGFloat = 1

    private struct ModelKey: Hashable {
        let key: UInt64
        let version: UInt64
        let width: Float
    }

    init(engine: TranscriptView) {
        self.engine = engine
        super.init(frame: .zero)
        alwaysBounceVertical = true
        keyboardDismissMode = .interactive
        contentInsetAdjustmentBehavior = .always
        showsVerticalScrollIndicator = true
        backgroundColor = .clear
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
        tap.cancelsTouchesInView = false
        addGestureRecognizer(tap)
        addInteraction(UIContextMenuInteraction(delegate: self))
        panGestureRecognizer.addTarget(self, action: #selector(panned(_:)))
        delegate = self
        memoryObserver = NotificationCenter.default.addObserver(forName: UIApplication.didReceiveMemoryWarningNotification, object: nil, queue: .main) { [weak self] _ in
            self?.cache.removeAll()
            self?.cacheOrder.removeAll()
            self?.pool.forEach { $0.removeFromSuperview() }
            self?.pool.removeAll()
        }
        MathSettings.apply(to: engine)
        mathObserver = NotificationCenter.default.addObserver(forName: MathSettings.didChange, object: nil, queue: .main) { [weak self] _ in
            guard let self else { return }
            MathSettings.apply(to: self.engine)
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    private var layoutWidth: CGFloat {
        max(0, bounds.width - adjustedContentInset.left - adjustedContentInset.right)
    }

    override func adjustedContentInsetDidChange() {
        super.adjustedContentInsetDidChange()
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let scale = UIFontMetrics(forTextStyle: .body).scaledValue(for: 17) / 17
        if layoutWidth != viewportWidth || scale != textScale {
            viewportWidth = layoutWidth
            textScale = scale
            engine.setViewport(width: Float(layoutWidth), textScale: Float(scale))
        }
        layoutRows()
        refreshRunway()
        reportDistance()
    }

    var maxOffsetY: CGFloat {
        max(-adjustedContentInset.top, contentSize.height + adjustedContentInset.bottom - bounds.height)
    }

    var distanceFromBottom: CGFloat { maxOffsetY - contentOffset.y }

    private var lastReportedY: CGFloat = 0

    private func reportDistance() {
        let distance = distanceFromBottom
        onDistanceFromBottom?(distance)
        let movingDown = contentOffset.y > lastReportedY + 0.1
        lastReportedY = contentOffset.y
        if !following, !isTracking, isDecelerating, movingDown || distance <= 0, distance < 70 {
            setFollowing(true)
        }
    }

    private func setFollowing(_ value: Bool) {
        guard following != value else { return }
        following = value
        onFollowChange?(value)
        if !value { stopSpring() }
    }

    @objc private func panned(_ pan: UIPanGestureRecognizer) {
        switch pan.state {
        case .began:
            setFollowing(false)
        case .ended, .cancelled:
            if distanceFromBottom < 70, pan.velocity(in: self).y <= 50 { setFollowing(true) }
        default:
            break
        }
    }

    func scrollViewShouldScrollToTop(_ scrollView: UIScrollView) -> Bool {
        setFollowing(false)
        return true
    }

    func releaseFollow() { setFollowing(false) }

    func scrollToBottom(animated: Bool) {
        setFollowing(true)
        if animated {
            startSpring()
        } else {
            stopSpring()
            contentOffset.y = maxOffsetY
        }
    }

    func settleEdgeEffect() {
        guard current != nil else { return }
        let target = following ? maxOffsetY : contentOffset.y
        contentOffset.y = target - 1
        contentOffset.y = target
    }

    func apply(_ frame: LayoutFrame) {
        let state = Signposts.transcript.beginInterval("apply-frame")
        let t0 = CACurrentMediaTime()
        defer {
            Signposts.transcript.endInterval("apply-frame", state)
            TranscriptPerf.maxApplyMs = max(TranscriptPerf.maxApplyMs, (CACurrentMediaTime() - t0) * 1000)
        }
        if frame.styleCount() != fonts.count { fonts.update(frame.styles()) }
        let first = current == nil || current?.rowCount() == 0
        var anchor: (key: UInt64, delta: CGFloat)?
        if !following, let old = current {
            let y = contentOffset.y + adjustedContentInset.top
            if let i = old.indexAt(y: Float(max(0, y))), let p = old.placement(index: i) {
                anchor = (p.key, contentOffset.y - CGFloat(p.y))
            }
        }
        let old = current
        current = frame
        if old == nil || old?.rowCount() == 0 {
            ToolRailView.quietUntil = CACurrentMediaTime() + 0.8
        }
        let animation = rowAnimation(old: old, new: frame)
        let height = contentHeight(for: frame)
        if contentSize.height != height || contentSize.width != layoutWidth {
            contentSize = CGSize(width: layoutWidth, height: height)
        }
        if first {
            for i in 0..<frame.rowCount() { if let p = frame.placement(index: i) { knownKeys.insert(p.key) } }
            contentOffset.y = maxOffsetY
        } else if following {
            if let old, old.width() != frame.width() {
                stopSpring()
                contentOffset.y = maxOffsetY
            } else if !isTracking {
                startSpring()
            }
        } else if let anchor, let i = frame.indexOf(key: anchor.key), let p = frame.placement(index: i) {
            let target = CGFloat(p.y) + anchor.delta
            if abs(target - contentOffset.y) > 0.5 {
                bounds.origin.y = target
            }
        }
        layoutRows(animation: animation)
    }

    private func rowAnimation(old: LayoutFrame?, new: LayoutFrame) -> UIViewPropertyAnimator? {
        guard let old, !UIAccessibility.isReduceMotionEnabled else { return nil }
        func height(_ f: LayoutFrame, _ key: UInt64) -> Float? {
            f.indexOf(key: key).flatMap { f.placement(index: $0)?.height }
        }
        if let key = pendingFold, let a = height(old, key), let b = height(new, key), a != b {
            pendingFold = nil
            return UIViewPropertyAnimator(duration: Motion.fold, curve: .easeOut)
        }
        let grew = visible.contains { key, view in
            view.kind == .tools && (height(new, key) ?? 0) > (height(old, key) ?? .greatestFiniteMagnitude)
        }
        return grew ? UIViewPropertyAnimator(duration: Motion.rowReveal, timingParameters: Motion.expo) : nil
    }

    private func layoutRows(animation: UIViewPropertyAnimator? = nil) {
        guard let frame = current else { return }
        var moves: [(RowView, CGRect)] = []
        let state = Signposts.transcript.beginInterval("layout-rows")
        let t0 = CACurrentMediaTime()
        defer {
            Signposts.transcript.endInterval("layout-rows", state)
            TranscriptPerf.maxLayoutMs = max(TranscriptPerf.maxLayoutMs, (CACurrentMediaTime() - t0) * 1000)
        }
        let y0 = contentOffset.y - overscan
        let y1 = contentOffset.y + bounds.height + overscan
        let placements = frame.rowsIn(y0: Float(y0), y1: Float(y1))
        var seen = Set<UInt64>(minimumCapacity: placements.count)
        let width = frame.width()
        for p in placements {
            seen.insert(p.key)
            let view: RowView
            if let v = visible[p.key] {
                view = v
            } else {
                view = pool.popLast() ?? { TranscriptPerf.viewsCreated += 1; return RowView() }()
                view.delegate = self
                visible[p.key] = view
                if view.superview !== self { addSubview(view) }
                view.isHidden = false
            }
            let stale = view.model == nil || view.version != p.version || view.model?.display.width != width || view.key != p.key
            if stale, view.key == p.key, view.model?.display.width == width,
               cache[ModelKey(key: p.key, version: p.version, width: width)] == nil {
                upgradeAsync(p, frame: frame)
            } else if stale {
                view.configure(model(for: p, frame: frame), kind: p.kind)
                view.uploadProgress = uploadProgress
                if !knownKeys.contains(p.key) {
                    knownKeys.insert(p.key)
                    view.alpha = 0
                    UIView.animate(withDuration: 0.28, delay: 0, options: [.curveEaseOut, .allowUserInteraction]) { view.alpha = 1 }
                }
            }
            let rect = CGRect(x: 0, y: CGFloat(p.y), width: layoutWidth, height: CGFloat(p.height))
            if view.frame != rect {
                if animation != nil, !view.frame.isEmpty, !stale || view.key == p.key {
                    moves.append((view, rect))
                } else {
                    view.frame = rect
                }
            }
        }
        for (key, view) in visible where !seen.contains(key) {
            visible[key] = nil
            view.isHidden = true
            view.layer.removeAllAnimations()
            view.alpha = 1
            pool.append(view)
        }
        if let animation, !moves.isEmpty {
            for (view, _) in moves where view.kind == .tools { view.clipsToBounds = true }
            animation.addAnimations { for (view, rect) in moves { view.frame = rect } }
            animation.addCompletion { _ in for (view, _) in moves { view.clipsToBounds = false } }
            animation.startAnimation()
        } else {
            for (view, rect) in moves { view.frame = rect }
        }
        prefetch(frame: frame, around: y0...y1)
    }

    private func model(for p: RowPlacement, frame: LayoutFrame) -> RowModel {
        let k = ModelKey(key: p.key, version: p.version, width: frame.width())
        if let m = cache[k] { return m }
        let state = Signposts.transcript.beginInterval("build-model-sync")
        let t0 = CACurrentMediaTime()
        TranscriptPerf.syncBuilds += 1
        defer {
            Signposts.transcript.endInterval("build-model-sync", state)
            TranscriptPerf.maxSyncBuildMs = max(TranscriptPerf.maxSyncBuildMs, (CACurrentMediaTime() - t0) * 1000)
        }
        let display = frame.display(index: p.index)!
        let m = RowModel(display: display, fonts: fonts)
        store(m, for: k)
        return m
    }

    private func store(_ m: RowModel, for k: ModelKey) {
        if cache[k] == nil { cacheOrder.append(k) }
        cache[k] = m
        if cacheOrder.count > 500 {
            for old in cacheOrder.prefix(100) { cache[old] = nil }
            cacheOrder.removeFirst(100)
        }
    }

    private func upgradeAsync(_ p: RowPlacement, frame: LayoutFrame) {
        let k = ModelKey(key: p.key, version: p.version, width: frame.width())
        guard !inflight.contains(k) else { return }
        inflight.insert(k)
        let fonts = self.fonts
        prefetchQueue.async { [weak self] in
            guard let d = frame.display(index: p.index) else { return }
            let model = RowModel(display: d, fonts: fonts)
            TranscriptPerf.asyncBuilds += 1
            DispatchQueue.main.async {
                guard let self else { return }
                self.inflight.remove(k)
                self.store(model, for: k)
                if let view = self.visible[p.key], let current = self.current,
                   let i = current.indexOf(key: p.key), current.placement(index: i)?.version == p.version {
                    view.configure(model, kind: p.kind)
                    view.uploadProgress = self.uploadProgress
                }
            }
        }
    }

    private func prefetch(frame: LayoutFrame, around band: ClosedRange<CGFloat>) {
        let ahead = bounds.height * 1.5
        let down = panGestureRecognizer.velocity(in: self).y <= 0
        let ranges = down
            ? [(band.upperBound, band.upperBound + ahead), (band.lowerBound - ahead / 2, band.lowerBound)]
            : [(band.lowerBound - ahead, band.lowerBound), (band.upperBound, band.upperBound + ahead / 2)]
        var todo: [RowPlacement] = []
        for (a, b) in ranges where b > 0 {
            for p in frame.rowsIn(y0: Float(a), y1: Float(b)) {
                let k = ModelKey(key: p.key, version: p.version, width: frame.width())
                if cache[k] == nil, !inflight.contains(k) {
                    inflight.insert(k)
                    todo.append(p)
                }
            }
        }
        guard !todo.isEmpty else { return }
        let fonts = self.fonts
        prefetchQueue.async { [weak self] in
            let built = todo.compactMap { p -> (ModelKey, RowModel)? in
                guard let d = frame.display(index: p.index) else { return nil }
                return (ModelKey(key: p.key, version: p.version, width: frame.width()), RowModel(display: d, fonts: fonts))
            }
            DispatchQueue.main.async {
                guard let self else { return }
                for (k, m) in built {
                    self.inflight.remove(k)
                    self.store(m, for: k)
                }
            }
        }
    }

    private func startSpring() {
        guard spring == nil else { return }
        let link = CADisplayLink(target: self, selector: #selector(springTick(_:)))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        link.add(to: .main, forMode: .common)
        lastSpringTick = CACurrentMediaTime()
        spring = link
    }

    private func stopSpring() {
        spring?.invalidate()
        spring = nil
    }

    @objc private func springTick(_ link: CADisplayLink) {
        let now = link.targetTimestamp
        let dt = min(1 / 30, max(0, now - lastSpringTick))
        lastSpringTick = now
        guard following, !isTracking else { return stopSpring() }
        let target = maxOffsetY
        let delta = target - contentOffset.y
        if abs(delta) < 0.5 {
            contentOffset.y = target
            return stopSpring()
        }
        if runwayHeight != nil {
            let frames = min(8, dt / (1.0 / 60))
            contentOffset.y += delta * CGFloat(1 - pow(Self.glideRetain, frames))
        } else {
            contentOffset.y += delta * CGFloat(1 - exp(-dt * 16))
        }
    }

    func firstUserBubble(in target: UIView) -> CGRect? {
        let rows = visible.values.filter { $0.kind == .user && !$0.isHidden }.sorted { $0.frame.minY < $1.frame.minY }
        for row in rows {
            guard let d = row.model?.display,
                  let box = d.boxes.first(where: { $0.color == .userBubble && $0.scroller == nil })
            else { continue }
            let r = CGRect(x: CGFloat(box.x), y: CGFloat(box.y), width: CGFloat(box.w), height: CGFloat(box.h))
            return row.convert(r, to: target)
        }
        return nil
    }

    @objc private func tapped(_ tap: UITapGestureRecognizer) {
        let point = tap.location(in: self)
        guard let row = visible.values.first(where: { !$0.isHidden && $0.frame.contains(point) }),
              let hit = row.link(at: tap.location(in: row))
        else { return }
        rowView(row, open: hit)
    }

    func rowView(_ view: RowView, toggle key: UInt64) {
        UISelectionFeedbackGenerator().selectionChanged()
        pendingFold = key
        engine.toggle(key: key)
    }

    func rowView(_ view: RowView, toggleDetail detail: UInt64, open: Bool) {
        pendingFold = view.key
        engine.toggleDetail(row: view.key, detail: detail, open: open)
    }

    func rowView(_ view: RowView, perform action: String) {
        onAction?(action)
    }

    func rowView(_ view: RowView, openSubagent docId: String, title: String, running: Bool) {
        onSubagent?(docId, title, running)
    }

    /// Dispatch on the core's classification, never the URL string, and
    /// never hand a target to the OS (plan §14 M1) — `mailto:` is the one
    /// exception: only the system's mail composer can take it.
    func rowView(_ view: RowView, open hit: LinkHit) {
        guard let vc = findViewController() else { return }
        switch hit.kind {
        case .imagePreview(let reference):
            // An image chip opens its upload full size, as its thumbnail did.
            Task { @MainActor [weak self, weak view, weak vc] in
                guard let image = await self?.imageFetcher?(reference), let view, let vc else { return }
                vc.present(ImageViewer(image: image, source: view), animated: true)
            }
        case .chat(let id, _):
            onOpenChat?(id)
        case .web(let url):
            openWebURL(url, in: vc)
        case .localhost(let port, let url):
            onOpenLocalhost?(port, url)
        case .file(let path, let line, let endLine, let outside):
            // Opens in the read-only viewer; long-press still copies the path.
            onOpenFile?(FileLink(path: path, line: line, endLine: endLine, outside: outside))
        case .unknown:
            break
        }
    }

    /// A validated web target: `http(s)` in the in-app browser, `mailto:`
    /// in the system's mail composer; anything else is dead by design.
    private func openWebURL(_ string: String, in vc: UIViewController) {
        // The core classifies `HTTPS://…` as web too: compare lowercase.
        guard let url = URL(string: string) else { return }
        let scheme = url.scheme?.lowercased()
        if scheme == "http" || scheme == "https" {
            let safari = SFSafariViewController(url: url)
            safari.preferredControlTintColor = Palette.accent
            vc.present(safari, animated: true)
        } else if scheme == "mailto" {
            UIApplication.shared.open(url)
        }
    }

    func rowView(_ view: RowView, imageFor reference: String, into imageView: UIImageView) {
        imageLoader?(reference, imageView)
    }

    func rowView(_ view: RowView, visualFor id: String) -> UIView? {
        if let live = visuals[id] { return live }
        guard let session = engine.visual(id: id) else { return nil }
        let live = VisualView(session: session, scale: traitCollection.displayScale)
        live.openURL = { [weak self] url in
            // A visual's link is classified like a reply's: a localhost one
            // is the chat computer's, never the phone's (it must not reach
            // the in-app browser); the rest is a web target. Nothing here
            // falls to the OS.
            guard let self, let vc = self.findViewController() else { return }
            if case .localhost(let port, let target) = classifyLink(target: url.absoluteString) {
                self.onOpenLocalhost?(port, target)
            } else {
                self.openWebURL(url.absoluteString, in: vc)
            }
        }
        visuals[id] = live
        return live
    }

    fileprivate func row(at point: CGPoint) -> RowView? {
        visible.values.first { !$0.isHidden && $0.frame.contains(point) }
    }
}

extension TranscriptListView: UIContextMenuInteractionDelegate {
    func contextMenuInteraction(_ interaction: UIContextMenuInteraction, configurationForMenuAtLocation location: CGPoint) -> UIContextMenuConfiguration? {
        guard let row = row(at: location), let model = row.model, let frame = current,
              let index = frame.indexOf(key: model.display.key)
        else { return nil }
        let block = model.display.copyText
        // A file link under the finger: plain text whose long-press copies
        // the path (plan §14 M1).
        let filePath = row.link(at: row.convert(location, from: self)).flatMap { hit -> String? in
            guard case .file(let path, _, _, _) = hit.kind else { return nil }
            return path
        }
        return UIContextMenuConfiguration(identifier: NSNumber(value: model.display.key), previewProvider: nil) { _ in
            var actions: [UIMenuElement] = []
            if let filePath {
                actions.append(UIAction(title: "Copy Path", image: UIImage(systemName: "doc.on.doc")) { _ in
                    UIPasteboard.general.string = filePath
                })
            }
            if !block.isEmpty {
                actions.append(UIAction(title: "Copy", image: UIImage(systemName: "doc.on.doc")) { _ in
                    UIPasteboard.general.string = block
                })
            }
            if let message = frame.messageText(index: index), !message.isEmpty, message != block {
                actions.append(UIAction(title: "Copy Message", image: UIImage(systemName: "doc.on.clipboard")) { _ in
                    UIPasteboard.general.string = message
                })
            }
            let selectable = frame.messageText(index: index) ?? block
            if !selectable.isEmpty {
                actions.append(UIAction(title: "Select Text", image: UIImage(systemName: "character.cursor.ibeam")) { [weak self] _ in
                    self?.presentSelection(selectable)
                })
            }
            return actions.isEmpty ? nil : UIMenu(children: actions)
        }
    }

    func contextMenuInteraction(_ interaction: UIContextMenuInteraction, previewForHighlightingMenuWithConfiguration configuration: UIContextMenuConfiguration) -> UITargetedPreview? {
        guard let key = (configuration.identifier as? NSNumber)?.uint64Value, let row = visible[key] else { return nil }
        let params = UIPreviewParameters()
        params.backgroundColor = Palette.background
        params.visiblePath = UIBezierPath(roundedRect: row.bounds.insetBy(dx: 8, dy: 0), cornerRadius: 16)
        return UITargetedPreview(view: row, parameters: params)
    }

    private func presentSelection(_ text: String) {
        guard let vc = findViewController() else { return }
        let sheet = SelectTextViewController(text: text)
        vc.present(UINavigationController(rootViewController: sheet), animated: true)
    }
}

extension UIView {
    func findViewController() -> UIViewController? {
        var r: UIResponder? = self
        while let next = r?.next {
            if let vc = next as? UIViewController { return vc }
            r = next
        }
        return nil
    }
}

final class SelectTextViewController: UIViewController {
    private let text: String
    private let mono: Bool

    init(text: String, title: String = "Select Text", mono: Bool = false) {
        self.text = text
        self.mono = mono
        super.init(nibName: nil, bundle: nil)
        self.title = title
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        let tv = UITextView()
        tv.text = text
        tv.isEditable = false
        tv.font = mono ? Fonts.ui(.mono, 14) : Fonts.ui(.sans, UIFontMetrics(forTextStyle: .body).scaledValue(for: 16.5))
        tv.textColor = Palette.text
        tv.backgroundColor = .clear
        tv.textContainerInset = UIEdgeInsets(top: 16, left: 14, bottom: 32, right: 14)
        tv.frame = view.bounds
        tv.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(tv)
        navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        if !mono { DispatchQueue.main.async { tv.selectAll(nil) } }
    }
}
