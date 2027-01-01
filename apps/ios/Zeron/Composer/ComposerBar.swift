import PhotosUI
import UIKit

struct StagedImage: Identifiable, Equatable {
    let id: String
    let name: String
    let data: Data
    let thumbnail: UIImage
}

enum DeliveryMode: String {
    case queue
    case steer
    case interrupt
}

struct ComposerChip: Equatable {
    let id: String
    let title: String
    let symbol: String?
    var tint: UIColor? = nil
    var icon: UIImage? = nil
}

final class ComposerBar: UIView, UITextViewDelegate, UIGestureRecognizerDelegate {
    enum Action: Equatable {
        case send
        case queue
        case stop
    }

    enum SendResult {
        case sent
        case kept
        case replaced
    }

    var onSend: ((String, [StagedImage], DeliveryMode) -> SendResult)?
    var onStop: (() -> Void)?
    var attachMenu: (() -> UIMenu)?
    var onChipTap: ((String, UIView) -> Void)?
    var onHeightChange: (() -> Void)?
    var onFocusChange: ((Bool) -> Void)?
    var mentionSearch: ((String) async -> [FileMatch])?
    var invocationSearch: ((String, Bool) async -> [InvocationMatch]?)?

    var running = false { didSet { if running != oldValue { refreshAction(animated: true) } } }
    var canSteer = false { didSet { refreshAction(animated: false) } }
    var preferredDelivery: DeliveryMode = .queue { didSet { refreshAction(animated: false) } }
    var placeholder = "Message" { didSet { placeholderLabel.text = placeholder } }
    var chips: [ComposerChip] = [] { didSet { if chips != oldValue { rebuildChips() } } }
    var chipMenus: [String: () -> UIMenu?] = [:] { didSet { applyChipMenus() } }
    var chipsAlwaysVisible = false { didSet { updateMode(animated: false) } }
    var images: [StagedImage] = [] { didSet { rebuildThumbs(); refreshAction(animated: true); updateMode(animated: true) } }

    var text: String {
        get { picks.encode(text: textView.text) }
        set {
            setPlain(picks.load(text: newValue))
            styleMentions()
            textChanged()
            updateMode(animated: false)
        }
    }

    let textView = UITextView()
    private let glass = Glass.surface(interactive: false, radius: 25)
    private let placeholderLabel = UILabel()
    private let attachButton = UIButton(type: .system)
    private let actionButton = UIButton(type: .system)
    private let thumbs = UIStackView()
    private let thumbsScroll = FadingScrollView()
    private let toolbar = UIView()
    private let chipStrip = UIStackView()
    private let chipScroll = FadingScrollView()
    private var textHeight: NSLayoutConstraint!
    private var thumbsHeight: NSLayoutConstraint!
    private var toolbarHeight: NSLayoutConstraint!
    private var compactConstraints: [NSLayoutConstraint] = []
    private var cardConstraints: [NSLayoutConstraint] = []
    private(set) var isCard = false
    private var currentAction: Action = .send
    private let picks = ComposerPicks()
    private var styled = false
    private let suggestions = MentionSuggestions()
    private var mentionQuery: ComposerQuery?
    private var mentionTask: Task<Void, Never>?

    private let font = Fonts.ui(.sans, UIFontMetrics(forTextStyle: .body).scaledValue(for: 16.5))
    private var maxLines: Int {
        if !isCard { return 2 }
        return traitCollection.verticalSizeClass == .compact ? 3 : 8
    }
    private static let control: CGFloat = 34
    private static let compactHeight: CGFloat = 50
    static var restHeight: CGFloat { compactHeight }

    override init(frame: CGRect) {
        super.init(frame: frame)
        build()
    }

    required init?(coder: NSCoder) { fatalError() }

    private func build() {
        glass.translatesAutoresizingMaskIntoConstraints = false
        addSubview(glass)
        let content = glass.contentView
        let tap = UITapGestureRecognizer(target: self, action: #selector(focusFromTap))
        tap.cancelsTouchesInView = false
        tap.delegate = self
        glass.addGestureRecognizer(tap)

        thumbsScroll.showsHorizontalScrollIndicator = false
        thumbsScroll.translatesAutoresizingMaskIntoConstraints = false
        thumbs.axis = .horizontal
        thumbs.spacing = 8
        thumbs.translatesAutoresizingMaskIntoConstraints = false
        thumbsScroll.addSubview(thumbs)
        content.addSubview(thumbsScroll)

        var attach = UIButton.Configuration.filled()
        attach.image = UIImage(systemName: "plus", withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
        attach.baseForegroundColor = Palette.text
        attach.baseBackgroundColor = Palette.controlFill
        attach.cornerStyle = .capsule
        attach.contentInsets = .zero
        attachButton.configuration = attach
        attachButton.accessibilityLabel = "Attach"
        attachButton.accessibilityIdentifier = "composer-attach"
        attachButton.translatesAutoresizingMaskIntoConstraints = false
        attachButton.menu = UIMenu(children: [UIDeferredMenuElement.uncached { [weak self] done in
            done(self?.attachMenu?().children ?? [])
        }])
        attachButton.showsMenuAsPrimaryAction = true
        content.addSubview(attachButton)

        textView.font = font
        textView.textColor = Palette.text
        textView.tintColor = Palette.accent
        textView.backgroundColor = .clear
        textView.delegate = self
        textView.isScrollEnabled = false
        textView.textContainerInset = UIEdgeInsets(top: 14, left: 0, bottom: 14, right: 0)
        textView.textContainer.lineFragmentPadding = 0
        textView.accessibilityIdentifier = "composer-input"
        textView.translatesAutoresizingMaskIntoConstraints = false
        textView.keyboardDismissMode = .interactive
        content.addSubview(textView)

        placeholderLabel.font = font
        placeholderLabel.textColor = Palette.tertiary
        placeholderLabel.text = placeholder
        placeholderLabel.isUserInteractionEnabled = false
        placeholderLabel.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(placeholderLabel)

        toolbar.translatesAutoresizingMaskIntoConstraints = false
        toolbar.clipsToBounds = true
        content.insertSubview(toolbar, at: 0)
        chipScroll.showsHorizontalScrollIndicator = false
        chipScroll.translatesAutoresizingMaskIntoConstraints = false
        chipStrip.axis = .horizontal
        chipStrip.spacing = 6
        chipStrip.alignment = .center
        chipStrip.translatesAutoresizingMaskIntoConstraints = false
        chipScroll.addSubview(chipStrip)
        toolbar.addSubview(chipScroll)

        actionButton.translatesAutoresizingMaskIntoConstraints = false
        actionButton.accessibilityIdentifier = "composer-send"
        actionButton.addAction(UIAction { [weak self] _ in self?.primaryAction() }, for: .touchUpInside)
        actionButton.setContentHuggingPriority(.required, for: .horizontal)
        content.addSubview(actionButton)

        let c = Self.control
        textHeight = textView.heightAnchor.constraint(equalToConstant: Self.compactHeight)
        thumbsHeight = thumbsScroll.heightAnchor.constraint(equalToConstant: 0)
        toolbarHeight = toolbar.heightAnchor.constraint(equalToConstant: 0)
        NSLayoutConstraint.activate([
            glass.topAnchor.constraint(equalTo: topAnchor),
            glass.leadingAnchor.constraint(equalTo: leadingAnchor),
            glass.trailingAnchor.constraint(equalTo: trailingAnchor),
            glass.bottomAnchor.constraint(equalTo: bottomAnchor),

            thumbsScroll.topAnchor.constraint(equalTo: content.topAnchor),
            thumbsScroll.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 12),
            thumbsScroll.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -12),
            thumbsHeight,
            thumbs.topAnchor.constraint(equalTo: thumbsScroll.contentLayoutGuide.topAnchor),
            thumbs.bottomAnchor.constraint(equalTo: thumbsScroll.contentLayoutGuide.bottomAnchor),
            thumbs.leadingAnchor.constraint(equalTo: thumbsScroll.contentLayoutGuide.leadingAnchor),
            thumbs.trailingAnchor.constraint(equalTo: thumbsScroll.contentLayoutGuide.trailingAnchor),
            thumbs.heightAnchor.constraint(equalTo: thumbsScroll.frameLayoutGuide.heightAnchor),

            textView.topAnchor.constraint(equalTo: thumbsScroll.bottomAnchor),
            textHeight,
            toolbar.topAnchor.constraint(equalTo: textView.bottomAnchor),
            toolbar.leadingAnchor.constraint(equalTo: content.leadingAnchor),
            toolbar.trailingAnchor.constraint(equalTo: content.trailingAnchor),
            toolbar.bottomAnchor.constraint(equalTo: content.bottomAnchor),
            toolbarHeight,

            placeholderLabel.leadingAnchor.constraint(equalTo: textView.leadingAnchor),
            placeholderLabel.trailingAnchor.constraint(lessThanOrEqualTo: textView.trailingAnchor),
            placeholderLabel.topAnchor.constraint(equalTo: textView.topAnchor, constant: 14),

            attachButton.widthAnchor.constraint(equalToConstant: c),
            attachButton.heightAnchor.constraint(equalToConstant: c),
            actionButton.heightAnchor.constraint(equalToConstant: c),
            actionButton.widthAnchor.constraint(greaterThanOrEqualToConstant: c),

            chipScroll.leadingAnchor.constraint(equalTo: attachButton.trailingAnchor, constant: 8),
            chipScroll.trailingAnchor.constraint(equalTo: actionButton.leadingAnchor, constant: -8),
            chipScroll.centerYAnchor.constraint(equalTo: toolbar.centerYAnchor),
            chipScroll.heightAnchor.constraint(equalToConstant: c),
            chipStrip.topAnchor.constraint(equalTo: chipScroll.contentLayoutGuide.topAnchor),
            chipStrip.bottomAnchor.constraint(equalTo: chipScroll.contentLayoutGuide.bottomAnchor),
            chipStrip.leadingAnchor.constraint(equalTo: chipScroll.contentLayoutGuide.leadingAnchor),
            chipStrip.trailingAnchor.constraint(equalTo: chipScroll.contentLayoutGuide.trailingAnchor),
            chipStrip.heightAnchor.constraint(equalTo: chipScroll.frameLayoutGuide.heightAnchor),
        ])
        compactConstraints = [
            attachButton.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 8),
            attachButton.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -8),
            actionButton.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -8),
            actionButton.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -8),
            textView.leadingAnchor.constraint(equalTo: attachButton.trailingAnchor, constant: 10),
            textView.trailingAnchor.constraint(equalTo: actionButton.leadingAnchor, constant: -8),
        ]
        cardConstraints = [
            attachButton.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 10),
            attachButton.centerYAnchor.constraint(equalTo: toolbar.centerYAnchor),
            actionButton.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -10),
            actionButton.centerYAnchor.constraint(equalTo: toolbar.centerYAnchor),
            textView.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 16),
            textView.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -16),
        ]
        NSLayoutConstraint.activate(compactConstraints)
        chipScroll.alpha = 0
        suggestions.isHidden = true
        suggestions.translatesAutoresizingMaskIntoConstraints = false
        refreshAction(animated: false)
    }

    func gestureRecognizer(_ g: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        var v = touch.view
        while let view = v, view !== glass {
            if view is UIControl { return false }
            v = view.superview
        }
        return true
    }

    @objc private func focusFromTap() {
        if !textView.isFirstResponder { textView.becomeFirstResponder() }
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard let root = findViewController()?.view, suggestions.superview !== root else { return }
        root.addSubview(suggestions)
        NSLayoutConstraint.activate([
            suggestions.leadingAnchor.constraint(equalTo: leadingAnchor),
            suggestions.trailingAnchor.constraint(equalTo: trailingAnchor),
            suggestions.bottomAnchor.constraint(equalTo: topAnchor, constant: -8),
        ])
    }

    private var wantsCard: Bool {
        chipsAlwaysVisible || textView.isFirstResponder || !images.isEmpty
    }

    private func updateMode(animated: Bool) {
        let card = wantsCard
        guard card != isCard else { return }
        isCard = card
        let change = {
            if card {
                NSLayoutConstraint.deactivate(self.compactConstraints)
                NSLayoutConstraint.activate(self.cardConstraints)
            } else {
                NSLayoutConstraint.deactivate(self.cardConstraints)
                NSLayoutConstraint.activate(self.compactConstraints)
            }
            self.toolbarHeight.constant = card ? 50 : 0
            self.chipScroll.alpha = card ? 1 : 0
            self.textView.textContainerInset = card ? UIEdgeInsets(top: 14, left: 0, bottom: 6, right: 0) : UIEdgeInsets(top: 14, left: 0, bottom: 14, right: 0)
            self.glass.cornerConfiguration = .uniformCorners(radius: .fixed(card ? 26 : 25))
            self.recomputeTextHeight()
            self.onHeightChange?()
            self.superview?.layoutIfNeeded()
        }
        guard animated, window != nil, !UIAccessibility.isReduceMotionEnabled else { return change() }
        UIView.animate(withDuration: 0.42, delay: 0, usingSpringWithDamping: 0.86, initialSpringVelocity: 0, options: [.allowUserInteraction, .beginFromCurrentState], animations: change)
    }

    private func updateMentionQuery() {
        mentionTask?.cancel()
        mentionQuery = composerQuery(text: textView.text, cursor: UInt32(textView.selectedRange.location))
        guard let q = mentionQuery else {
            setSuggestionsVisible(false)
            return
        }
        mentionTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(120))
            guard !Task.isCancelled, let self else { return }
            let loading = Task { [weak self] in
                try? await Task.sleep(for: .milliseconds(300))
                guard !Task.isCancelled, let self, q.trigger != .file, self.mentionQuery == q, self.suggestions.isHidden else { return }
                self.suggestions.show(note: "Loading…")
                self.setSuggestionsVisible(true)
            }
            let rows = await self.rows(for: q)
            loading.cancel()
            guard !Task.isCancelled, self.mentionQuery == q else { return }
            if let rows { self.suggestions.show(rows) } else { self.suggestions.show(note: "Couldn't load commands and skills") }
            self.setSuggestionsVisible(rows?.isEmpty != true)
        }
    }

    private func rows(for q: ComposerQuery) async -> [Suggestion]? {
        if q.trigger == .file {
            return await (mentionSearch?(q.query) ?? []).prefix(5).map { file in
                let parts = file.path.split(separator: "/").map(String.init)
                return Suggestion(title: parts.last ?? file.path, detail: parts.dropLast().joined(separator: "/"), symbol: file.isDir ? "folder" : "doc.text") { [weak self] in
                    guard let self else { return }
                    self.insert(self.picks.addFile(path: file.path, isDir: file.isDir))
                }
            }
        }
        guard let invocationSearch else { return [] }
        return await invocationSearch(q.query, q.trigger == .dollar)?.map { found in
            Suggestion(title: found.token, detail: found.detail, symbol: found.kind == .command ? "command" : "wand.and.stars") { [weak self] in
                guard let self else { return }
                self.insert(self.picks.addInvocation(picked: found))
            }
        }
    }

    private func setSuggestionsVisible(_ visible: Bool) {
        guard suggestions.isHidden == visible else { return }
        suggestions.isHidden = false
        suggestions.alpha = visible ? 0 : 1
        suggestions.transform = visible ? CGAffineTransform(translationX: 0, y: 8) : .identity
        UIView.animate(withDuration: 0.22, delay: 0, options: [.curveEaseOut, .beginFromCurrentState]) {
            self.suggestions.alpha = visible ? 1 : 0
            self.suggestions.transform = visible ? .identity : CGAffineTransform(translationX: 0, y: 8)
        } completion: { _ in
            if !visible { self.suggestions.isHidden = true }
        }
    }

    private func insert(_ token: String) {
        guard let q = mentionQuery else { return }
        UISelectionFeedbackGenerator().selectionChanged()
        let start = Int(q.start)
        let ns = textView.text as NSString
        let typed = NSRange(location: start, length: (q.query as NSString).length + 1)
        setPlain(ns.replacingCharacters(in: typed, with: token + " "))
        textView.selectedRange = NSRange(location: start + (token as NSString).length + 1, length: 0)
        mentionQuery = nil
        setSuggestionsVisible(false)
        styleMentions()
        textChanged()
    }

    private var plainAttributes: [NSAttributedString.Key: Any] { [.font: font, .foregroundColor: Palette.text] }

    private func setPlain(_ text: String) {
        textView.attributedText = NSAttributedString(string: text, attributes: plainAttributes)
        textView.typingAttributes = plainAttributes
        styled = false
    }

    private func styleMentions() {
        guard textView.markedTextRange == nil else { return }
        let ranges = picks.ranges(text: textView.text)
        guard styled || !ranges.isEmpty else { return }
        let selected = textView.selectedRange
        let text = NSMutableAttributedString(string: textView.text, attributes: plainAttributes)
        for r in ranges {
            text.addAttributes([.foregroundColor: Palette.accent, .font: Fonts.ui(.sansMedium, font.pointSize)], range: NSRange(location: Int(r.start), length: Int(r.end - r.start)))
        }
        textView.attributedText = text
        textView.selectedRange = selected
        textView.typingAttributes = plainAttributes
        styled = !ranges.isEmpty
    }

    @discardableResult
    override func becomeFirstResponder() -> Bool { textView.becomeFirstResponder() }

    @discardableResult
    override func resignFirstResponder() -> Bool { textView.resignFirstResponder() }

    func textViewDidBeginEditing(_ textView: UITextView) {
        updateMode(animated: true)
        onFocusChange?(true)
    }

    func textViewDidEndEditing(_ textView: UITextView) {
        setSuggestionsVisible(false)
        updateMode(animated: true)
        textView.setContentOffset(.zero, animated: false)
        onFocusChange?(false)
    }

    private func rebuildChips() {
        chipStrip.arrangedSubviews.forEach { $0.removeFromSuperview() }
        for chip in chips {
            var config = UIButton.Configuration.filled()
            config.title = chip.title
            if let icon = chip.icon {
                config.image = icon
            } else if let symbol = chip.symbol {
                config.image = UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 11.5, weight: .semibold))
            }
            config.imagePadding = chip.id == "pr" ? 5 : 6
            config.baseForegroundColor = chip.tint.map { $0.withAlphaComponent(0.85) } ?? Palette.text
            config.baseBackgroundColor = chip.tint.map { $0.withAlphaComponent(0.1) } ?? Palette.controlFill
            config.cornerStyle = .capsule
            config.contentInsets = NSDirectionalEdgeInsets(top: 7, leading: 11, bottom: 7, trailing: 11)
            config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attrs in
                var a = attrs
                let mono = chip.id == "pr"
                a.font = Fonts.ui(mono ? .monoMedium : .sansMedium, mono ? 12.5 : 13.5)
                return a
            }
            let b = UIButton(configuration: config)
            b.accessibilityIdentifier = "composer-chip-\(chip.id)"
            b.setContentHuggingPriority(.required, for: .horizontal)
            b.setContentCompressionResistancePriority(.required, for: .horizontal)
            b.addAction(UIAction { [weak self, weak b] _ in
                guard let self, let b else { return }
                self.onChipTap?(chip.id, b)
            }, for: .touchUpInside)
            chipStrip.addArrangedSubview(b)
        }
        applyChipMenus()
    }

    private func applyChipMenus() {
        for case let b as UIButton in chipStrip.arrangedSubviews {
            guard let id = b.accessibilityIdentifier?.replacingOccurrences(of: "composer-chip-", with: ""),
                  let provider = chipMenus[id]
            else { continue }
            b.menu = provider()
            b.showsMenuAsPrimaryAction = b.menu != nil
        }
    }

    func addImages(_ new: [StagedImage]) {
        images.append(contentsOf: new.prefix(max(0, 8 - images.count)))
    }

    func clearImages() { images.removeAll() }

    private func rebuildThumbs() {
        thumbs.arrangedSubviews.forEach { $0.removeFromSuperview() }
        for img in images {
            let iv = UIImageView(image: img.thumbnail)
            iv.contentMode = .scaleAspectFill
            iv.clipsToBounds = true
            iv.layer.cornerRadius = 14
            iv.layer.cornerCurve = .continuous
            iv.layer.borderWidth = 1 / max(1, traitCollection.displayScale)
            iv.layer.borderColor = Palette.hairline.resolvedColor(with: window?.traitCollection ?? traitCollection).cgColor
            iv.isUserInteractionEnabled = true
            iv.translatesAutoresizingMaskIntoConstraints = false
            iv.widthAnchor.constraint(equalToConstant: 56).isActive = true
            iv.heightAnchor.constraint(equalToConstant: 56).isActive = true
            var x = UIButton.Configuration.filled()
            x.image = UIImage(systemName: "xmark", withConfiguration: UIImage.SymbolConfiguration(pointSize: 8, weight: .bold))
            x.baseBackgroundColor = UIColor.black.withAlphaComponent(0.55)
            x.baseForegroundColor = .white
            x.cornerStyle = .capsule
            x.contentInsets = .zero
            let remove = UIButton(configuration: x)
            remove.accessibilityLabel = "Remove image"
            remove.translatesAutoresizingMaskIntoConstraints = false
            remove.addAction(UIAction { [weak self] _ in
                UIView.animate(withDuration: 0.25) { self?.images.removeAll { $0.id == img.id } }
            }, for: .touchUpInside)
            iv.addSubview(remove)
            NSLayoutConstraint.activate([
                remove.topAnchor.constraint(equalTo: iv.topAnchor, constant: 4),
                remove.trailingAnchor.constraint(equalTo: iv.trailingAnchor, constant: -4),
                remove.widthAnchor.constraint(equalToConstant: 18),
                remove.heightAnchor.constraint(equalToConstant: 18),
            ])
            thumbs.addArrangedSubview(iv)
        }
        thumbsHeight.constant = images.isEmpty ? 0 : 68
        thumbs.layoutMargins = UIEdgeInsets(top: 12, left: 0, bottom: 0, right: 0)
        thumbs.isLayoutMarginsRelativeArrangement = true
        onHeightChange?()
    }

    func textViewDidChange(_ textView: UITextView) {
        textChanged()
        styleMentions()
        updateMentionQuery()
    }

    func textViewDidChangeSelection(_ textView: UITextView) {
        if mentionQuery != nil { updateMentionQuery() }
    }

    private func recomputeTextHeight() {
        let preview = !isCard
        let lines = preview ? maxLines : 0
        let breakMode: NSLineBreakMode = preview ? .byTruncatingTail : .byWordWrapping
        if textView.textContainer.maximumNumberOfLines != lines || textView.textContainer.lineBreakMode != breakMode {
            textView.textContainer.maximumNumberOfLines = lines
            textView.textContainer.lineBreakMode = breakMode
        }
        let width = max(40, textView.bounds.width)
        let fitting = textView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        let insets = textView.textContainerInset.top + textView.textContainerInset.bottom
        let maxHeight = font.lineHeight * CGFloat(maxLines) + insets
        let minHeight: CGFloat = isCard ? 46 : Self.compactHeight
        textView.isScrollEnabled = !preview && fitting > maxHeight
        if preview { textView.contentOffset = .zero }
        textHeight.constant = preview ? max(minHeight, fitting) : min(max(minHeight, fitting), maxHeight)
    }

    private func textChanged() {
        placeholderLabel.isHidden = !textView.text.isEmpty
        let before = textHeight.constant
        updateMode(animated: true)
        recomputeTextHeight()
        if abs(textHeight.constant - before) > 0.5 {
            UIView.animate(withDuration: 0.18, delay: 0, options: [.beginFromCurrentState, .allowUserInteraction]) {
                self.onHeightChange?()
                self.superview?.layoutIfNeeded()
            }
        }
        refreshAction(animated: true)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if textView.bounds.width > 0, !textView.text.isEmpty, abs(textView.contentSize.height - textHeight.constant) > 1 {
            recomputeTextHeight()
        }
    }

    private var hasContent: Bool {
        !textView.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !images.isEmpty
    }

    private func refreshAction(animated: Bool) {
        let action: Action = running ? (hasContent ? .queue : .stop) : .send
        let enabled = action == .stop || hasContent
        let steering = action == .queue && preferredDelivery == .steer && canSteer
        var config = UIButton.Configuration.filled()
        config.cornerStyle = .capsule
        let symbol: String
        switch action {
        case .send:
            symbol = "arrow.up"
            config.baseBackgroundColor = enabled ? Palette.accent : Palette.controlFill
            config.baseForegroundColor = enabled ? .white : Palette.tertiary
            config.contentInsets = .zero
        case .queue:
            symbol = "arrow.up"
            config.baseBackgroundColor = Palette.accent
            config.baseForegroundColor = .white
            config.contentInsets = .zero
        case .stop:
            symbol = "stop.fill"
            config.baseBackgroundColor = Palette.text
            config.baseForegroundColor = Palette.background
            config.contentInsets = .zero
        }
        config.image = UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: action == .stop ? 11 : 15, weight: .bold))
        let changed = currentAction != action
        currentAction = action
        let apply = {
            self.actionButton.configuration = config
            self.actionButton.isEnabled = enabled
            self.superview?.layoutIfNeeded()
        }
        if animated, changed, window != nil {
            UIView.animate(withDuration: 0.32, delay: 0, usingSpringWithDamping: 0.8, initialSpringVelocity: 0, options: [.allowUserInteraction, .beginFromCurrentState], animations: apply)
            actionButton.imageView?.addSymbolEffect(.bounce.byLayer, options: .nonRepeating)
        } else {
            apply()
        }
        switch action {
        case .send: actionButton.accessibilityLabel = "Send message"
        case .queue: actionButton.accessibilityLabel = steering ? "Steer" : "Queue message"
        case .stop: actionButton.accessibilityLabel = "Stop response"
        }
        if action == .queue {
            var items: [UIMenuElement] = [
                UIAction(title: "Queue for next turn", image: UIImage(systemName: "text.line.last.and.arrowtriangle.forward")) { [weak self] _ in self?.send(.queue) },
            ]
            if canSteer {
                items.append(UIAction(title: "Steer now", subtitle: "Deliver into the running turn", image: UIImage(systemName: "arrow.turn.down.right")) { [weak self] _ in self?.send(.steer) })
            }
            items.append(UIAction(title: "Stop and send", image: UIImage(systemName: "stop.circle"), attributes: .destructive) { [weak self] _ in self?.send(.interrupt) })
            actionButton.menu = UIMenu(title: "While the agent works", children: items)
            actionButton.showsMenuAsPrimaryAction = false
        } else {
            actionButton.menu = nil
        }
    }

    private func primaryAction() {
        switch currentAction {
        case .stop:
            UIImpactFeedbackGenerator(style: .rigid).impactOccurred()
            onStop?()
        case .send:
            send(.queue)
        case .queue:
            send(canSteer ? preferredDelivery : (preferredDelivery == .steer ? .queue : preferredDelivery))
        }
    }

    private func send(_ mode: DeliveryMode) {
        guard hasContent else { return }
        UIImpactFeedbackGenerator(style: .medium).impactOccurred()
        let body = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let staged = images
        let result = onSend?(body, staged, mode) ?? .sent
        guard result != .kept else { return }
        setSuggestionsVisible(false)
        guard result == .sent else { return }
        text = ""
        images = []
    }

    override var keyCommands: [UIKeyCommand]? {
        [UIKeyCommand(title: "Send", action: #selector(commandReturn), input: "\r", modifierFlags: .command)]
    }

    @objc private func commandReturn() {
        if hasContent { primaryAction() }
    }
}
