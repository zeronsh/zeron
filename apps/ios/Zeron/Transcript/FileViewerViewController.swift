import UIKit

/// A file a transcript names (the core's `LinkKind.file`, plan §16.6): the
/// path as written, the lines to land on, and whether the core thinks it is
/// outside the chat's folder (a hint — the core anchors the path itself).
struct FileLink: Equatable {
    let path: String
    /// 1-based first line to show and highlight.
    let line: Int?
    /// 1-based last line of the highlighted range (inclusive).
    let endLine: Int?
    let outside: Bool

    init(path: String, line: UInt32?, endLine: UInt32?, outside: Bool) {
        self.path = path
        self.line = line.map(Int.init)
        self.endLine = endLine.map(Int.init)
        self.outside = outside
    }

    /// The lines to highlight, 1-based and inclusive (`nil`: none).
    var highlight: ClosedRange<Int>? {
        guard let line, line >= 1 else { return nil }
        return line...max(line, endLine ?? line)
    }

    var name: String {
        let tail = path.split(separator: "/", omittingEmptySubsequences: true).last
        return tail.map(String.init) ?? path
    }
}

extension UIViewController {
    /// Open a transcript's file link in the read-only viewer, over whatever
    /// is showing. `chatId` is the chat whose computer holds the file: a
    /// subagent's transcript passes its root chat's.
    func presentFile(_ file: FileLink, chatId: String, app: AppModel) {
        guard let client = app.client else {
            return Toast.show("Couldn't open the file. Try again.", in: view.window)
        }
        let viewer = FileViewerViewController(client: client, chatId: chatId, file: file, deviceName: app.row(chatId)?.deviceName)
        let nav = UINavigationController(rootViewController: viewer)
        // A sheet over a sheet (a subagent's transcript) is still the file.
        (presentedViewController ?? self).present(nav, animated: true)
    }
}

/// Read-only text of a file on the chat's computer: coloured by the core
/// (`highlightCode`, the transcript's code palette), opened on the link's
/// line with its range highlighted. A file that can't be shown says why.
final class FileViewerViewController: UIViewController, UITableViewDataSource, UITableViewDelegate {
    private enum State {
        case loading
        case text(Loaded)
        case notText(String, symbol: String, detail: String)
        case failed(FileError)
    }

    /// The text, split into lines once.
    private struct Loaded {
        let text: String
        let lines: [String]
        let truncated: Bool
    }

    private let client: CoreClient
    private let chatId: String
    private let file: FileLink
    private let deviceName: String?
    private var state = State.loading
    private var loadTask: Task<Void, Never>?
    private var highlightTask: Task<Void, Never>?
    /// Colour spans per line, once the core has parsed the file.
    private var spans: [[CodeSpan]] = []
    private var didLand = false

    private let table = UITableView(frame: .zero, style: .plain)
    private let spinner = UIActivityIndicatorView(style: .medium)
    private let notice = UIStackView()

    private var font: UIFont { Fonts.ui(.mono, UIFontMetrics(forTextStyle: .body).scaledValue(for: 13)) }

    /// Past this a line is cut for display (a minified bundle would stall
    /// the label); Copy still has all of it.
    private static let maxLineLength = 3000

    init(client: CoreClient, chatId: String, file: FileLink, deviceName: String?) {
        self.client = client
        self.chatId = chatId
        self.file = file
        self.deviceName = deviceName
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    deinit {
        loadTask?.cancel()
        highlightTask?.cancel()
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.codeBackground
        navigationItem.title = file.name
        navigationItem.subtitle = file.path
        navigationItem.largeTitleDisplayMode = .never
        navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItem?.accessibilityIdentifier = "file-viewer-done"
        syncMenu()

        table.dataSource = self
        table.delegate = self
        table.register(CodeLineCell.self, forCellReuseIdentifier: CodeLineCell.reuse)
        table.separatorStyle = .none
        table.backgroundColor = .clear
        table.allowsSelection = false
        table.rowHeight = UITableView.automaticDimension
        table.estimatedRowHeight = font.lineHeight + 2
        table.accessibilityIdentifier = "file-viewer-text"
        table.frame = view.bounds
        table.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        table.isHidden = true
        view.addSubview(table)

        spinner.translatesAutoresizingMaskIntoConstraints = false
        spinner.hidesWhenStopped = true
        spinner.accessibilityIdentifier = "file-viewer-loading"
        view.addSubview(spinner)

        notice.axis = .vertical
        notice.alignment = .center
        notice.spacing = 10
        notice.translatesAutoresizingMaskIntoConstraints = false
        notice.accessibilityIdentifier = "file-viewer-notice"
        view.addSubview(notice)

        NSLayoutConstraint.activate([
            spinner.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            spinner.centerYAnchor.constraint(equalTo: view.safeAreaLayoutGuide.centerYAnchor),
            notice.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            notice.centerYAnchor.constraint(equalTo: view.safeAreaLayoutGuide.centerYAnchor, constant: -30),
            notice.leadingAnchor.constraint(greaterThanOrEqualTo: view.safeAreaLayoutGuide.leadingAnchor, constant: 32),
            notice.trailingAnchor.constraint(lessThanOrEqualTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -32),
        ])
        // Dynamic Type: rows are measured at the font's size.
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (self: FileViewerViewController, _) in
            self.table.estimatedRowHeight = self.font.lineHeight + 2
            self.table.reloadData()
        }
        load()
    }

    // MARK: Loading

    private func load() {
        loadTask?.cancel()
        highlightTask?.cancel()
        spans = []
        didLand = false
        show(.loading)
        let (client, chatId, file) = (client, chatId, file)
        loadTask = Task { [weak self] in
            do {
                let content = try await client.readFile(chatId: chatId, path: file.path, outside: file.outside)
                guard !Task.isCancelled else { return }
                self?.loaded(content)
            } catch let error as FileError {
                guard !Task.isCancelled else { return }
                self?.show(.failed(error))
            } catch {
                guard !Task.isCancelled else { return }
                self?.show(.failed(.Other(message: error.localizedDescription)))
            }
        }
    }

    private func loaded(_ content: FileContent) {
        guard !content.binary, let text = content.text else {
            return show(.notText("Binary file", symbol: "doc.zipper", detail: "There's no text to show for \(file.name)."))
        }
        let truncated = content.truncated
        let language = content.language
        highlightTask?.cancel()
        highlightTask = Task { [weak self] in
            // Off the main thread: a big file is a lot of lines.
            let lines = await Task.detached(priority: .userInitiated) { Self.lines(of: text) }.value
            guard !Task.isCancelled, let self else { return }
            self.show(.text(Loaded(text: text, lines: lines, truncated: truncated)))
            guard let language else { return }
            await self.colour(text, as: language)
        }
    }

    /// The text's lines, split on `\n` exactly where the core does (it
    /// numbers lines and offsets its colour spans by them): by byte, since
    /// `"\r\n"` is one `Character` and would fold two lines into one. A
    /// trailing newline ends the last line; it doesn't start another. A line
    /// keeps its `\r`; it is dropped when the line is shown.
    nonisolated private static func lines(of text: String) -> [String] {
        var lines = text.utf8.split(separator: UInt8(ascii: "\n"), omittingEmptySubsequences: false)
            .map { String(decoding: $0, as: UTF8.self) }
        if lines.count > 1, lines.last == "" { lines.removeLast() }
        return lines
    }

    private func colour(_ text: String, as language: String) async {
        // The core parses the whole text: off the main thread, once.
        let found = await Task.detached(priority: .userInitiated) {
            highlightCode(text: text, language: language)
        }.value
        guard !Task.isCancelled, !found.isEmpty else { return }
        spans = found
        for case let cell as CodeLineCell in table.visibleCells {
            if let row = table.indexPath(for: cell)?.row { configure(cell, row: row) }
        }
    }

    private func show(_ new: State) {
        state = new
        notice.arrangedSubviews.forEach { $0.removeFromSuperview() }
        spinner.stopAnimating()
        table.isHidden = true
        switch new {
        case .loading:
            spinner.startAnimating()
        case .text(let loaded):
            table.isHidden = false
            table.reloadData()
            table.tableFooterView = loaded.truncated ? footer("The file was cut short.") : nil
            land()
        case .notText(let title, let symbol, let detail):
            showNotice(symbol: symbol, title: title, detail: detail, retry: false)
        case .failed(let error):
            let (symbol, title, detail, retry) = describe(error)
            showNotice(symbol: symbol, title: title, detail: detail, retry: retry)
        }
        syncMenu()
    }

    /// Why a file isn't shown: icon, headline, detail, whether trying again
    /// can help.
    private func describe(_ error: FileError) -> (String, String, String, Bool) {
        let device = deviceName ?? "the chat's computer"
        switch error {
        case .NotFound:
            return ("doc.questionmark", "File not found", "\(file.path) isn't on \(device).", false)
        case .TooLarge:
            return ("doc.badge.ellipsis", "Too large to preview", "Files over 8 MB aren't sent to your phone.", false)
        case .Blocked:
            return ("lock", "Can't open this file", "\(device) won't share it.", false)
        case .NetworkPath:
            return ("network.slash", "Network files aren't opened", "\(file.path) is on a network share.", false)
        case .Offline:
            return ("wifi.slash", "\(deviceName ?? "The computer") is offline", "Open the file again when it's back online.", true)
        case .NotAFile:
            return ("folder", "Not a file", "\(file.path) is a folder or a link to nothing.", false)
        case .Unsupported:
            return ("arrow.down.app", "Update Zeron on \(device)", "This version can't send files to your phone yet.", false)
        case .Other(let message):
            return ("exclamationmark.triangle", "Couldn't read the file", message, true)
        }
    }

    private func showNotice(symbol: String, title: String, detail: String, retry: Bool) {
        let icon = UIImageView(image: UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 34, weight: .light)))
        icon.tintColor = Palette.tertiary
        let heading = UILabel()
        heading.text = title
        heading.font = Fonts.ui(.sansSemibold, UIFontMetrics(forTextStyle: .headline).scaledValue(for: 17))
        heading.textColor = Palette.text
        heading.textAlignment = .center
        heading.numberOfLines = 0
        heading.accessibilityIdentifier = "file-viewer-title"
        let body = UILabel()
        body.text = detail
        body.font = Fonts.ui(.sans, UIFontMetrics(forTextStyle: .subheadline).scaledValue(for: 14))
        body.textColor = Palette.secondary
        body.textAlignment = .center
        body.numberOfLines = 0
        body.lineBreakMode = .byTruncatingMiddle
        body.accessibilityIdentifier = "file-viewer-detail"
        [icon, heading, body].forEach(notice.addArrangedSubview)
        notice.setCustomSpacing(16, after: icon)
        if retry {
            var config = UIButton.Configuration.tinted()
            config.title = "Try Again"
            config.baseForegroundColor = Palette.accent
            config.baseBackgroundColor = Palette.accent
            let button = UIButton(configuration: config, primaryAction: UIAction { [weak self] _ in self?.load() })
            button.accessibilityIdentifier = "file-viewer-retry"
            notice.addArrangedSubview(button)
            notice.setCustomSpacing(18, after: body)
        }
    }

    private func footer(_ text: String) -> UIView {
        let label = UILabel()
        label.text = text
        label.font = Fonts.ui(.sans, 13)
        label.textColor = Palette.secondary
        label.textAlignment = .center
        label.frame = CGRect(x: 0, y: 0, width: 0, height: 56)
        return label
    }

    private func syncMenu() {
        var items: [UIMenuElement] = [
            UIAction(title: "Copy Path", image: UIImage(systemName: "doc.on.doc")) { [file] _ in
                UIPasteboard.general.string = file.path
            },
        ]
        if case .text(let loaded) = state {
            items.append(UIAction(title: "Copy Contents", image: UIImage(systemName: "doc.on.clipboard")) { _ in
                UIPasteboard.general.string = loaded.text
            })
        }
        let more = UIBarButtonItem(image: UIImage(systemName: "ellipsis"), menu: UIMenu(children: items))
        more.accessibilityLabel = "More"
        more.accessibilityIdentifier = "file-viewer-menu"
        navigationItem.leftBarButtonItem = more
    }

    // MARK: Landing on the line

    /// Scroll the link's first line into view, a little below the top so the
    /// lines before it show. Rows size themselves, so the estimate drifts
    /// when earlier lines wrap: land again once they have been measured.
    private func land() {
        guard !didLand, case .text(let loaded) = state, let range = file.highlight, !loaded.lines.isEmpty else { return }
        didLand = true
        let row = min(max(0, range.lowerBound - 1 - 2), loaded.lines.count - 1)
        let go = { [weak self] in
            guard let self, case .text = self.state else { return }
            self.table.layoutIfNeeded()
            self.table.scrollToRow(at: IndexPath(row: row, section: 0), at: .top, animated: false)
        }
        go()
        DispatchQueue.main.async(execute: go)
    }

    // MARK: Table

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        if case .text(let loaded) = state { return loaded.lines.count }
        return 0
    }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: CodeLineCell.reuse, for: indexPath) as! CodeLineCell
        configure(cell, row: indexPath.row)
        return cell
    }

    private func configure(_ cell: CodeLineCell, row: Int) {
        guard case .text(let loaded) = state, row < loaded.lines.count else { return }
        let number = row + 1
        let marked = file.highlight?.contains(number) ?? false
        cell.configure(
            number: number,
            digits: String(loaded.lines.count).count,
            text: attributed(loaded.lines[row], row: row),
            font: font,
            highlighted: marked
        )
    }

    private func attributed(_ line: String, row: Int) -> NSAttributedString {
        var shown = line
        if shown.hasSuffix("\r") { shown.removeLast() }
        // Cut in the unit the length is counted in (UTF-16, as the core's
        // spans are), not through a character.
        var cut = false
        let units = shown as NSString
        if units.length > Self.maxLineLength {
            let end = units.rangeOfComposedCharacterSequence(at: Self.maxLineLength - 1).upperBound
            shown = units.substring(to: end)
            cut = true
        }
        let out = NSMutableAttributedString(string: shown, attributes: [
            .font: font,
            .foregroundColor: Palette.color(.codeText),
        ])
        if row < spans.count {
            let length = out.length
            for span in spans[row] {
                let start = Int(span.start), end = min(Int(span.end), length)
                guard start < end else { continue }
                out.addAttribute(.foregroundColor, value: Palette.color(span.role), range: NSRange(location: start, length: end - start))
            }
        }
        if cut {
            out.append(NSAttributedString(string: "…", attributes: [.font: font, .foregroundColor: Palette.tertiary]))
        }
        return out
    }
}

/// One line of the file: its number in a gutter, then the text, wrapped.
private final class CodeLineCell: UITableViewCell {
    static let reuse = "code-line"

    private let gutter = UILabel()
    private let body = UILabel()
    private let bar = UIView()
    private var gutterWidth: NSLayoutConstraint!

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        backgroundColor = .clear
        selectionStyle = .none
        gutter.textAlignment = .right
        gutter.setContentCompressionResistancePriority(.required, for: .horizontal)
        body.numberOfLines = 0
        body.lineBreakMode = .byCharWrapping
        bar.backgroundColor = Palette.accent
        bar.isHidden = true
        for view in [bar, gutter, body] as [UIView] {
            view.translatesAutoresizingMaskIntoConstraints = false
            contentView.addSubview(view)
        }
        gutterWidth = gutter.widthAnchor.constraint(equalToConstant: 30)
        let guide = contentView.layoutMarginsGuide
        NSLayoutConstraint.activate([
            bar.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            bar.topAnchor.constraint(equalTo: contentView.topAnchor),
            bar.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
            bar.widthAnchor.constraint(equalToConstant: 3),
            gutter.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 10),
            gutterWidth,
            gutter.topAnchor.constraint(equalTo: body.topAnchor),
            body.leadingAnchor.constraint(equalTo: gutter.trailingAnchor, constant: 10),
            body.trailingAnchor.constraint(equalTo: guide.trailingAnchor),
            body.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 1),
            body.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -1),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(number: Int, digits: Int, text: NSAttributedString, font: UIFont, highlighted: Bool) {
        body.attributedText = text.length == 0 ? NSAttributedString(string: " ", attributes: [.font: font]) : text
        gutter.font = font
        gutter.text = String(number)
        gutter.textColor = highlighted ? Palette.accent : Palette.tertiary
        // Wide enough for the file's last line number.
        let digit = ("0" as NSString).size(withAttributes: [.font: font]).width
        gutterWidth.constant = ceil(digit * CGFloat(max(digits, 2)))
        contentView.backgroundColor = highlighted ? Palette.accentSoft : .clear
        bar.isHidden = !highlighted
        isAccessibilityElement = true
        accessibilityIdentifier = "file-line-\(number)"
        accessibilityLabel = "Line \(number): \(text.string)"
        accessibilityValue = highlighted ? "Highlighted" : nil
    }

    override func prepareForReuse() {
        super.prepareForReuse()
        bar.isHidden = true
        contentView.backgroundColor = .clear
    }
}
