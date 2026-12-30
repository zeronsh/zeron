import UIKit

struct DraftHandoff {
    let scene: UIView
    let sceneFrame: CGRect
    let composer: UIView
    let composerFrame: CGRect
    let text: String
    let textFrame: CGRect

    @MainActor
    static func capture(from vc: UIViewController, composer: ComposerBar, text: String) -> DraftHandoff? {
        guard let window = vc.view.window else { return nil }
        composer.textView.alpha = 0
        let composerSnap = image(of: composer, afterScreenUpdates: true)
        composer.textView.alpha = 1
        let composerFrame = composer.convert(composer.bounds, to: window)
        let tv = composer.textView
        let inset = tv.textContainerInset
        let textFrame = tv.convert(CGRect(x: inset.left, y: inset.top, width: tv.bounds.width - inset.left - inset.right, height: max(20, tv.bounds.height - inset.top - inset.bottom)), to: window)
        let host = vc.navigationController?.view ?? vc.view!
        composer.alpha = 0
        let scene = image(of: host, afterScreenUpdates: true)
        let sceneFrame = host.convert(host.bounds, to: window)
        return DraftHandoff(scene: scene, sceneFrame: sceneFrame, composer: composerSnap, composerFrame: composerFrame, text: text, textFrame: textFrame)
    }
}

extension DraftHandoff {
    @MainActor
    static func image(of view: UIView, afterScreenUpdates: Bool) -> UIView {
        let format = UIGraphicsImageRendererFormat.preferred()
        let image = UIGraphicsImageRenderer(bounds: view.bounds, format: format).image { _ in
            view.drawHierarchy(in: view.bounds, afterScreenUpdates: afterScreenUpdates)
        }
        let iv = UIImageView(image: image)
        iv.frame = view.bounds
        return iv
    }
}

@MainActor
enum DraftHandoffAnimator {
    static func run(_ h: DraftHandoff, into session: SessionViewController, window: UIWindow, completion: (() -> Void)? = nil) {
        let reduce = UIAccessibility.isReduceMotionEnabled
        h.scene.frame = h.sceneFrame
        h.composer.frame = h.composerFrame
        let bubble = BubbleFlight(text: h.text)
        bubble.frame = BubbleFlight.frame(aroundText: h.textFrame)
        for v in [h.scene, h.composer, bubble] as [UIView] {
            v.isUserInteractionEnabled = false
            window.addSubview(v)
        }
        if h.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { bubble.isHidden = true }
        window.layoutIfNeeded()
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
            animate(h, bubble: bubble, session: session, window: window, reduce: reduce, completion: completion)
        }
    }

    private static func animate(_ h: DraftHandoff, bubble: BubbleFlight, session: SessionViewController, window: UIWindow, reduce: Bool, completion: (() -> Void)?) {
        let composerTarget = session.arrivalComposerFrame(in: window)

        UIView.animate(withDuration: reduce ? 0.2 : 0.32, delay: 0, options: [.curveEaseOut]) {
            h.scene.alpha = 0
            if !reduce { h.scene.transform = CGAffineTransform(scaleX: 0.985, y: 0.985) }
        }
        ComposerGlide.run(view: h.composer, from: h.composerFrame, duration: reduce ? 0.2 : 0.55) {
            let live = session.arrivalComposerFrame(in: window) ?? composerTarget ?? h.composerFrame
            return CGRect(x: live.minX, y: live.maxY - h.composerFrame.height, width: h.composerFrame.width, height: h.composerFrame.height)
        }
        UIView.animate(withDuration: 0.18, delay: reduce ? 0 : 0.36, options: [.curveEaseInOut]) {
            session.revealArrivalComposer()
            h.composer.alpha = 0
        }
        UIView.animate(withDuration: 0.35, delay: reduce ? 0 : 0.12, options: [.curveEaseOut]) {
            session.revealArrivalTranscript()
        }

        waitForBubble(session, window: window, tries: 0) { target in
            let target = target ?? CGRect(x: window.bounds.width - 16 - min(bubble.bounds.width, window.bounds.width * 0.8), y: window.safeAreaInsets.top + 60, width: min(bubble.bounds.width, window.bounds.width * 0.8), height: bubble.bounds.height)
            UIView.animate(withDuration: reduce ? 0.2 : 0.5, delay: 0, usingSpringWithDamping: 0.86, initialSpringVelocity: 0, options: [.beginFromCurrentState]) {
                bubble.frame = target
                bubble.settle()
                bubble.layoutIfNeeded()
            } completion: { _ in
                session.finishArrival()
                UIView.animate(withDuration: 0.14) {
                    bubble.alpha = 0
                } completion: { _ in
                    bubble.removeFromSuperview()
                    h.scene.removeFromSuperview()
                    h.composer.removeFromSuperview()
                    completion?()
                }
            }
        }
    }

    private static func waitForBubble(_ session: SessionViewController, window: UIWindow, tries: Int, _ go: @escaping (CGRect?) -> Void) {
        session.view.layoutIfNeeded()
        if let frame = session.arrivalBubbleFrame(in: window) { return go(frame) }
        guard tries < 20 else { return go(nil) }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.016) {
            waitForBubble(session, window: window, tries: tries + 1, go)
        }
    }
}

@MainActor
private final class ComposerGlide: NSObject {
    private var link: CADisplayLink?
    private let view: UIView
    private let from: CGRect
    private let duration: CFTimeInterval
    private let target: () -> CGRect
    private let start = CACurrentMediaTime()
    private var retain: ComposerGlide?

    static func run(view: UIView, from: CGRect, duration: CFTimeInterval, target: @escaping () -> CGRect) {
        let glide = ComposerGlide(view: view, from: from, duration: duration, target: target)
        glide.retain = glide
        let link = CADisplayLink(target: glide, selector: #selector(tick))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        link.add(to: .main, forMode: .common)
        glide.link = link
    }

    private init(view: UIView, from: CGRect, duration: CFTimeInterval, target: @escaping () -> CGRect) {
        self.view = view
        self.from = from
        self.duration = duration
        self.target = target
    }

    @objc private func tick() {
        let t = min(1, (CACurrentMediaTime() - start) / duration)
        let e = 1 - pow(1 - t, 4)
        let to = target()
        func lerp(_ a: CGFloat, _ b: CGFloat) -> CGFloat { a + (b - a) * CGFloat(e) }
        view.frame = CGRect(x: lerp(from.minX, to.minX), y: lerp(from.minY, to.minY), width: lerp(from.width, to.width), height: lerp(from.height, to.height))
        if t >= 1 || view.superview == nil {
            link?.invalidate()
            link = nil
            retain = nil
        }
    }
}

private final class BubbleFlight: UIView {
    private let label = UILabel()
    private let fill = UIView()
    static let pad = UIEdgeInsets(top: 10, left: 15, bottom: 10, right: 15)

    init(text: String) {
        super.init(frame: .zero)
        fill.backgroundColor = Palette.userBubble
        fill.layer.cornerRadius = 20
        fill.layer.cornerCurve = .continuous
        fill.alpha = 0
        addSubview(fill)
        label.text = text
        label.numberOfLines = 0
        label.lineBreakMode = .byClipping
        label.font = Fonts.ui(.sans, UIFontMetrics(forTextStyle: .body).scaledValue(for: 16.5))
        label.textColor = Palette.text
        addSubview(label)
    }

    required init?(coder: NSCoder) { fatalError() }

    static func frame(aroundText r: CGRect) -> CGRect {
        CGRect(x: r.minX - pad.left, y: r.minY - pad.top, width: r.width + pad.left + pad.right, height: r.height + pad.top + pad.bottom)
    }

    func settle() { fill.alpha = 1 }

    override func layoutSubviews() {
        super.layoutSubviews()
        fill.frame = bounds
        label.frame = bounds.inset(by: Self.pad)
    }
}
