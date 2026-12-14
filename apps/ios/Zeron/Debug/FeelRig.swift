import UIKit
import os

/// `-feel`: numbers for how the app feels, written to `Documents/feel.json`
/// and emitted as signposts (subsystem `sh.zeron.ios`, category `feel`).
///
/// - **Marks** are moments, in ms since the process started: the first frame,
///   the front page, the composer taking focus, the keyboard, a send, the
///   sender's own bubble, the first row of the reply.
/// - **Phases** are stretches of interaction (the keyboard rising, a reply
///   streaming, a scroll). Each records frame pacing off a display link
///   (frames, late frames, hitch ms per second, the worst frame), what the
///   main thread spent per frame in CPU time (unlike wall time, a busy host
///   doesn't inflate it), how far the transcript's content stepped in a
///   single frame while nobody was scrolling it (a jump), and whether the
///   scroll offset ever rested past the end of the content (a blank band).
/// - **Tracks** sample a view's on-screen frame every frame of a keyboard
///   transition, so the composer's ride on the keyboard can be plotted.
///
/// Off, every call is one branch. The rig compiles in debug builds only.
enum Feel {
    #if DEBUG
    static let enabled = ProcessInfo.processInfo.arguments.contains("-feel")
    /// `-feel-hardware-keyboard`: text inputs take no software keyboard, as
    /// with a keyboard attached (a simulator has no way to attach one).
    static let hardwareKeyboard = ProcessInfo.processInfo.arguments.contains("-feel-hardware-keyboard")
    #else
    static let enabled = false
    static let hardwareKeyboard = false
    #endif

    /// A moment. `once` keeps only the first in the process; `perTurn` keeps
    /// the first since the last send.
    static func mark(_ name: String, once: Bool = false, perTurn: Bool = false) {
        #if DEBUG
        if enabled { FeelRig.shared.mark(name, once: once, perTurn: perTurn) }
        #endif
    }

    static func begin(_ phase: String) {
        #if DEBUG
        if enabled { FeelRig.shared.begin(phase) }
        #endif
    }

    static func end(_ phase: String) {
        #if DEBUG
        if enabled { FeelRig.shared.end(phase) }
        #endif
    }

    /// Sample this view's frame through keyboard transitions.
    static func track(_ name: String, _ view: UIView) {
        #if DEBUG
        if enabled { FeelRig.shared.track(name, view) }
        #endif
    }

    /// One layout pass of a transcript: where its content sits on screen.
    static func transcript(_ list: TranscriptListView) {
        #if DEBUG
        if enabled { FeelRig.shared.sample(list) }
        #endif
    }

    static func start(window: UIWindow) {
        #if DEBUG
        if enabled { FeelRig.shared.start(window: window) }
        #endif
    }
}

#if DEBUG
final class FeelRig: NSObject {
    static let shared = FeelRig()
    private static let signposter = OSSignposter(subsystem: "sh.zeron.ios", category: "feel")

    private struct Phase {
        var runs = 0
        var frames = 0
        var seconds = 0.0
        var late = 0
        var hitchMs = 0.0
        var worstMs = 0.0
        var cpu: [Double] = []
        var maxStep = 0.0
        var snaps: [[String: Double]] = []
        var strandedFrames = 0
        var strandedMax = 0.0
        var since = 0.0
        var state: OSSignpostIntervalState?
    }

    private struct Track {
        weak var view: UIView?
        var samples: [[Double]] = []
    }

    private let processStart = FeelRig.processStartUptime()
    private var events: [[String: Any]] = []
    private var firsts: [String: Double] = [:]
    private var turnSeen = Set<String>()
    private var phases: [String: Phase] = [:]
    private var open = Set<String>()
    private var tracks: [String: Track] = [:]
    private var keyboards: [[String: Any]] = []
    private var link: CADisplayLink?
    private var lastTick = 0.0
    private var lastCPU = 0.0
    private var sawFirstFrame = false
    private weak var window: UIWindow?
    private var writePending = false
    private var anchor: (list: ObjectIdentifier, key: UInt64, y: CGFloat, height: CGFloat, step: CGFloat)?

    /// ms since the process started.
    private var now: Double { (ProcessInfo.processInfo.systemUptime - processStart) * 1000 }

    func start(window: UIWindow) {
        guard link == nil else { return }
        self.window = window
        mark("window.visible", once: true, perTurn: false)
        let link = CADisplayLink(target: self, selector: #selector(tick(_:)))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        link.add(to: .main, forMode: .common)
        self.link = link
        let center = NotificationCenter.default
        for (name, label) in [
            (UIResponder.keyboardWillShowNotification, "keyboard.willShow"),
            (UIResponder.keyboardDidShowNotification, "keyboard.didShow"),
            (UIResponder.keyboardWillHideNotification, "keyboard.willHide"),
            (UIResponder.keyboardDidHideNotification, "keyboard.didHide"),
        ] {
            center.addObserver(forName: name, object: nil, queue: .main) { [weak self] note in
                self?.keyboard(label, note)
            }
        }
        center.addObserver(forName: UIApplication.willResignActiveNotification, object: nil, queue: .main) { [weak self] _ in
            self?.write()
        }
    }

    func mark(_ name: String, once: Bool, perTurn: Bool) {
        if once, firsts[name] != nil { return }
        if perTurn {
            if turnSeen.contains(name) { return }
            turnSeen.insert(name)
        }
        if name == "send.tap" { turnSeen.removeAll() }
        let t = now
        if firsts[name] == nil { firsts[name] = t }
        events.append(["t": t, "name": name])
        Self.signposter.emitEvent("mark", "\(name, privacy: .public)")
        scheduleWrite()
    }

    func begin(_ name: String) {
        guard !open.contains(name) else { return }
        open.insert(name)
        var phase = phases[name] ?? Phase()
        phase.runs += 1
        phase.since = now
        phase.state = Self.signposter.beginInterval("phase", "\(name, privacy: .public)")
        phases[name] = phase
        events.append(["t": now, "name": "\(name).begin"])
    }

    func end(_ name: String) {
        guard open.remove(name) != nil, var phase = phases[name] else { return }
        if let state = phase.state { Self.signposter.endInterval("phase", state) }
        phase.state = nil
        phases[name] = phase
        events.append(["t": now, "name": "\(name).end", "ms": now - phase.since])
        scheduleWrite()
    }

    func track(_ name: String, _ view: UIView) {
        tracks[name] = Track(view: view, samples: tracks[name]?.samples ?? [])
    }

    private func keyboard(_ label: String, _ note: Notification) {
        var entry: [String: Any] = ["t": now, "name": label]
        if let end = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect {
            entry["top"] = Double(end.minY)
            entry["height"] = Double(end.height)
        }
        if let d = note.userInfo?[UIResponder.keyboardAnimationDurationUserInfoKey] as? Double { entry["duration"] = d }
        keyboards.append(entry)
        mark(label, once: false, perTurn: false)
        switch label {
        case "keyboard.willShow":
            end("keyboard.hide")
            begin("keyboard.show")
        case "keyboard.didShow": end("keyboard.show")
        case "keyboard.willHide":
            end("keyboard.show")
            begin("keyboard.hide")
        default: end("keyboard.hide")
        }
    }

    @objc private func tick(_ link: CADisplayLink) {
        if !sawFirstFrame {
            sawFirstFrame = true
            mark("frame.first", once: true, perTurn: false)
        }
        let cpu = Self.mainThreadCPU()
        defer {
            lastTick = link.timestamp
            lastCPU = cpu
        }
        guard lastTick > 0, !open.isEmpty else { return }
        let dt = link.timestamp - lastTick
        let budget = link.targetTimestamp - link.timestamp
        let late = dt - budget
        let cpuMs = (cpu - lastCPU) * 1000
        for name in open {
            guard var phase = phases[name] else { continue }
            phase.frames += 1
            phase.seconds += dt
            if late > budget * 0.5 {
                phase.late += 1
                phase.hitchMs += late * 1000
            }
            phase.worstMs = max(phase.worstMs, dt * 1000)
            if phase.cpu.count < 20_000 { phase.cpu.append(cpuMs) }
            phases[name] = phase
        }
        if open.contains("keyboard.show") || open.contains("keyboard.hide"), let window {
            let t = now
            for (name, var track) in tracks {
                guard let view = track.view, view.window != nil, track.samples.count < 4_000 else { continue }
                let layer = view.layer.presentation() ?? view.layer
                let frame = layer.convert(layer.bounds, to: window.layer.presentation() ?? window.layer)
                track.samples.append([t, Double(frame.minY), Double(frame.maxY)])
                tracks[name] = track
            }
        }
    }

    /// Content that moves on screen when nobody is moving it is what reads
    /// as a jump. The row under the middle of the viewport is the witness:
    /// its on-screen y, layout pass to layout pass. A row whose height changed
    /// was re-laid, not moved, so it sits that pass out.
    func sample(_ list: TranscriptListView) {
        guard let (key, y, height) = list.feelAnchor() else {
            anchor = nil
            return
        }
        let id = ObjectIdentifier(list)
        let scrolling = list.isTracking || list.isDragging || list.isDecelerating
        var step: CGFloat = 0
        if let last = anchor, last.list == id, last.key == key, abs(last.height - height) < 1, !scrolling {
            step = y - last.y
            let size = abs(Double(step))
            for name in open {
                guard var phase = phases[name] else { continue }
                phase.maxStep = max(phase.maxStep, size)
                // A step from rest, not a glide that built up to it.
                if size >= 24, abs(last.step) < 2, phase.snaps.count < 200 {
                    phase.snaps.append(["t": now, "pt": Double(step)])
                }
                phases[name] = phase
            }
        }
        anchor = (id, key, y, height, step)
        let past = Double(list.contentOffset.y - list.maxOffsetY)
        if past > 1, !scrolling {
            for name in open {
                guard var phase = phases[name] else { continue }
                phase.strandedFrames += 1
                phase.strandedMax = max(phase.strandedMax, past)
                phases[name] = phase
            }
        }
    }

    private func scheduleWrite() {
        guard !writePending else { return }
        writePending = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) { [weak self] in
            self?.writePending = false
            self?.write()
        }
    }

    private func percentile(_ sorted: [Double], _ p: Double) -> Double {
        guard !sorted.isEmpty else { return 0 }
        return sorted[min(sorted.count - 1, Int(Double(sorted.count) * p))]
    }

    func write() {
        var out: [String: Any] = [:]
        out["marks"] = firsts
        out["events"] = events
        out["keyboards"] = keyboards
        var phaseOut: [String: Any] = [:]
        for (name, phase) in phases {
            let cpu = phase.cpu.sorted()
            phaseOut[name] = [
                "runs": phase.runs,
                "frames": phase.frames,
                "seconds": phase.seconds,
                "lateFrames": phase.late,
                "hitchMsPerS": phase.seconds > 0 ? phase.hitchMs / phase.seconds : 0,
                "worstFrameMs": phase.worstMs,
                "mainCpuMsP50": percentile(cpu, 0.5),
                "mainCpuMsP95": percentile(cpu, 0.95),
                "mainCpuMsMax": cpu.last ?? 0,
                "framesOver8ms": cpu.filter { $0 > 8.33 }.count,
                "framesOver16ms": cpu.filter { $0 > 16.67 }.count,
                "maxStepPt": phase.maxStep,
                "snaps": phase.snaps,
                "strandedFrames": phase.strandedFrames,
                "strandedMaxPt": phase.strandedMax,
            ] as [String: Any]
        }
        out["phases"] = phaseOut
        out["tracks"] = tracks.mapValues(\.samples)
        if let window {
            out["screen"] = ["width": Double(window.bounds.width), "height": Double(window.bounds.height)]
        }
        guard let data = try? JSONSerialization.data(withJSONObject: out, options: [.sortedKeys]) else { return }
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        try? data.write(to: docs.appendingPathComponent("feel.json"), options: .atomic)
    }

    private static func processStartUptime() -> Double {
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.stride
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
        guard sysctl(&mib, 4, &info, &size, nil, 0) == 0 else { return ProcessInfo.processInfo.systemUptime }
        let started = info.kp_proc.p_un.__p_starttime
        let wall = Double(started.tv_sec) + Double(started.tv_usec) / 1_000_000
        let ago = Date().timeIntervalSince1970 - wall
        return ProcessInfo.processInfo.systemUptime - ago
    }

    private static func mainThreadCPU() -> Double {
        var info = thread_basic_info()
        var count = mach_msg_type_number_t(MemoryLayout<thread_basic_info>.size / MemoryLayout<integer_t>.size)
        let port = mach_thread_self()
        defer { mach_port_deallocate(mach_task_self_, port) }
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                thread_info(port, thread_flavor_t(THREAD_BASIC_INFO), $0, &count)
            }
        }
        guard result == KERN_SUCCESS else { return 0 }
        return Double(info.user_time.seconds) + Double(info.user_time.microseconds) / 1_000_000
            + Double(info.system_time.seconds) + Double(info.system_time.microseconds) / 1_000_000
    }
}

/// `-feel-frame duo-open|duo-folded|<width>x<height>[:compact|:regular]`
/// runs the shell at another device's size and size classes inside a larger
/// simulator: an iPhone Duo where no simulator for it is installed, or an
/// iPad window narrower than the screen. The frame sits bottom-left so the
/// keyboard rises over it as it would on the device. The `feel-frame-toggle`
/// button outside the frame resizes it live (a Duo folds or unfolds, a
/// window goes back to full screen), as a resize would on the device.
final class FormFactorFrameController: UIViewController, AppRouter {
    private struct Shape {
        var size: CGSize?
        var regular: Bool
    }

    private let shell: UIViewController
    private var shapes: [Shape]
    private var index = 0
    private let toggle = UIButton(type: .custom)

    static func wrap(_ shell: UIViewController) -> UIViewController {
        let args = ProcessInfo.processInfo.arguments
        guard let i = args.firstIndex(of: "-feel-frame"), i + 1 < args.count else { return shell }
        let spec = args[i + 1]
        let folded = Shape(size: CGSize(width: 466, height: 678), regular: false)
        let unfolded = Shape(size: CGSize(width: 669, height: 951), regular: true)
        switch spec {
        case "duo-open": return FormFactorFrameController(shell: shell, shapes: [unfolded, folded])
        case "duo-folded": return FormFactorFrameController(shell: shell, shapes: [folded, unfolded])
        default:
            let parts = spec.split(separator: ":")
            let dims = parts.first?.split(separator: "x").compactMap { Double($0) } ?? []
            guard dims.count == 2 else { return shell }
            let regular = parts.count > 1 ? parts[1] == "regular" : dims[0] >= 640
            let window = Shape(size: CGSize(width: dims[0], height: dims[1]), regular: regular)
            return FormFactorFrameController(shell: shell, shapes: [window, Shape(size: nil, regular: true)])
        }
    }

    private init(shell: UIViewController, shapes: [Shape]) {
        self.shell = shell
        self.shapes = shapes
        super.init(nibName: nil, bundle: nil)
        applyTraits()
    }

    required init?(coder: NSCoder) { fatalError() }

    private func applyTraits() {
        traitOverrides.horizontalSizeClass = shapes[index].regular ? .regular : .compact
        traitOverrides.verticalSizeClass = .regular
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        addChild(shell)
        view.addSubview(shell.view)
        shell.didMove(toParent: self)
        toggle.accessibilityIdentifier = "feel-frame-toggle"
        toggle.accessibilityLabel = "Resize the frame"
        toggle.addAction(UIAction { [weak self] _ in self?.resize() }, for: .touchUpInside)
        view.addSubview(toggle)
    }

    private func resize() {
        index = (index + 1) % shapes.count
        Feel.mark("frame.resize")
        UIView.animate(withDuration: 0.5, delay: 0, usingSpringWithDamping: 0.9, initialSpringVelocity: 0, options: [.allowUserInteraction]) {
            self.applyTraits()
            self.view.setNeedsLayout()
            self.view.layoutIfNeeded()
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let size = shapes[index].size ?? view.bounds.size
        let fitted = CGSize(width: min(size.width, view.bounds.width), height: min(size.height, view.bounds.height))
        shell.view.frame = CGRect(x: 0, y: view.bounds.height - fitted.height, width: fitted.width, height: fitted.height)
        toggle.frame = CGRect(x: view.bounds.width - 44, y: view.safeAreaInsets.top, width: 44, height: 44)
    }

    private var inner: AppRouter? { shell as? AppRouter }
    func openSession(_ chatId: String) { inner?.openSession(chatId) }
    func presentNewSession(prompt: String?) { inner?.presentNewSession(prompt: prompt) }
    func showSettings() { inner?.showSettings() }
    func showSearch() { inner?.showSearch() }
}
#endif
