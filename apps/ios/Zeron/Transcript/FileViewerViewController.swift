import ImageIO
import UIKit

/// A file a transcript names (the core's `LinkKind.file`): the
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
/// line with its range highlighted. A picture (PNG, JPEG, GIF, WebP) is drawn
/// instead, fitted to the screen and zoomable. A file that can't be shown says
/// why.
final class FileViewerViewController: UIViewController, UITableViewDataSource, UITableViewDelegate {
    private enum State {
        case loading
        case text(Loaded)
        case image(Picture)
        case notText(String, symbol: String, detail: String)
        case failed(FileError)
    }

    /// The text, split into lines once.
    private struct Loaded {
        let text: String
        let lines: [String]
        let truncated: Bool
    }

    /// A decoded picture and the line under it.
    private struct Picture {
        let image: UIImage
        let caption: String
    }

    /// The picture, decoded off the main thread.
    private struct Decoded: @unchecked Sendable {
        let image: UIImage
        let pixels: CGSize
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
    /// Whether the failure on screen came from the bytes call (its cap is not
    /// the text read's).
    private var readBytes = false
    private var zoom: ZoomableImageView?

    private let table = UITableView(frame: .zero, style: .plain)
    private let spinner = UIActivityIndicatorView(style: .medium)
    private let notice = UIStackView()
    private let caption = UILabel()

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

        caption.font = Fonts.ui(.sans, UIFontMetrics(forTextStyle: .footnote).scaledValue(for: 12))
        caption.textColor = Palette.secondary
        caption.textAlignment = .center
        caption.numberOfLines = 0
        caption.adjustsFontForContentSizeCategory = true
        caption.translatesAutoresizingMaskIntoConstraints = false
        caption.isHidden = true
        caption.accessibilityIdentifier = "file-viewer-caption"
        view.addSubview(caption)

        NSLayoutConstraint.activate([
            caption.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor, constant: 16),
            caption.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -16),
            caption.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor, constant: -8),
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
        readBytes = false
        show(.loading)
        let (client, chatId, file) = (client, chatId, file)
        // Nothing in here holds `self` across an await: a dismissed viewer is
        // freed (its `deinit` cancels this task) and the bytes call and the
        // decode stop with it.
        loadTask = Task { [weak self] in
            do {
                let content = try await client.readFile(chatId: chatId, path: file.path, outside: file.outside)
                guard !Task.isCancelled else { return }
                if content.binary {
                    // Not text: a picture is drawn, anything else says so.
                    let outcome = await Self.readPicture(client: client, chatId: chatId, file: file)
                    guard !Task.isCancelled else { return }
                    self?.show(outcome, tooLarge: nil)
                } else {
                    self?.loaded(content)
                }
            } catch let error as FileError {
                guard !Task.isCancelled else { return }
                if case .TooLarge = error, Self.hasPictureExtension(file.name) {
                    // The text read stops at 8 MB, the bytes call at 10 MiB: a
                    // picture in between can still be drawn.
                    let outcome = await Self.readPicture(client: client, chatId: chatId, file: file)
                    guard !Task.isCancelled else { return }
                    self?.show(outcome, tooLarge: error)
                } else {
                    self?.show(.failed(error))
                }
            } catch {
                guard !Task.isCancelled else { return }
                self?.show(.failed(.Other(message: error.localizedDescription)))
            }
        }
    }

    private func notBinaryText() {
        show(.notText("Binary file", symbol: "doc.zipper", detail: "There's no text to show for \(file.name)."))
    }

    /// What reading a binary file's bytes came to.
    private enum PictureOutcome: Sendable {
        case picture(Decoded, mime: String, size: UInt64)
        case notPicture
        /// The computer can't say (`Unsupported`, `Other`).
        case unknown
        case failed(FileError)
    }

    /// Show the outcome. `tooLarge` is the text read's refusal this was a second
    /// try after: an answer that isn't a picture or a failure keeps it.
    private func show(_ outcome: PictureOutcome, tooLarge: FileError?) {
        readBytes = true
        switch outcome {
        case .picture(let decoded, let mime, let size):
            readBytes = false
            show(.image(Picture(image: decoded.image, caption: Self.caption(pixels: decoded.pixels, mime: mime, size: size))))
        case .notPicture:
            notBinaryText()
        case .unknown:
            if let tooLarge {
                readBytes = false
                show(.failed(tooLarge))
            } else {
                notBinaryText()
            }
        case .failed(let error):
            show(.failed(error))
        }
    }

    /// Ask the computer for a binary file's bytes once and decode them if they
    /// are a picture. An older computer (`Unsupported`) or a folder the core
    /// can't anchor (`Other`) can't tell. Off the main thread, and free of the
    /// viewer: it only returns what to show.
    nonisolated private static func readPicture(client: CoreClient, chatId: String, file: FileLink) async -> PictureOutcome {
        do {
            let bytes = try await client.readFileBytes(chatId: chatId, path: file.path, outside: file.outside)
            guard !Task.isCancelled, bytes.isImage else { return .notPicture }
            let (data, mime, size) = (bytes.bytes, bytes.mime, bytes.size)
            let decoded = await Task.detached(priority: .userInitiated) { decode(data) }.value
            guard let decoded else { return .notPicture }
            return .picture(decoded, mime: mime, size: size)
        } catch let error as FileError {
            switch error {
            case .Unsupported, .Other: return .unknown
            default: return .failed(error)
            }
        } catch {
            return .unknown
        }
    }

    /// A name the bytes call may draw (its own list: PNG, JPEG, GIF, WebP).
    nonisolated private static func hasPictureExtension(_ name: String) -> Bool {
        ["png", "jpg", "jpeg", "gif", "webp"].contains((name as NSString).pathExtension.lowercased())
    }

    /// A screen-sized bitmap of the picture, and its real size in pixels (a
    /// huge photo is cut down to what a phone can show, not decoded whole).
    nonisolated private static func decode(_ data: Data) -> Decoded? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil), CGImageSourceGetCount(source) > 0 else { return nil }
        let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
        var width = (properties?[kCGImagePropertyPixelWidth] as? Int) ?? 0
        var height = (properties?[kCGImagePropertyPixelHeight] as? Int) ?? 0
        // EXIF orientations 5-8 lay the picture on its side.
        if let orientation = properties?[kCGImagePropertyOrientation] as? Int, (5...8).contains(orientation) {
            swap(&width, &height)
        }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: 4096,
        ]
        guard let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        let pixels = width > 0 && height > 0 ? CGSize(width: width, height: height) : CGSize(width: cg.width, height: cg.height)
        return Decoded(image: UIImage(cgImage: cg, scale: 1, orientation: .up), pixels: pixels)
    }

    /// `96 × 64 · PNG · 1.2 KB`.
    private static func caption(pixels: CGSize, mime: String, size: UInt64) -> String {
        let kind = mime.split(separator: "/").last.map { $0.uppercased() }
        let bytes = ByteCountFormatter.string(fromByteCount: Int64(clamping: size), countStyle: .file)
        let parts = ["\(Int(pixels.width)) × \(Int(pixels.height))", kind, bytes].compactMap { $0 }
        return parts.joined(separator: " · ")
    }

    private func loaded(_ content: FileContent) {
        guard !content.binary, let text = content.text else { return notBinaryText() }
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
        caption.isHidden = true
        zoom?.removeFromSuperview()
        zoom = nil
        switch new {
        case .loading:
            spinner.startAnimating()
        case .text(let loaded):
            table.isHidden = false
            table.reloadData()
            table.tableFooterView = loaded.truncated ? footer("The file was cut short.") : nil
            land()
        case .image(let picture):
            showPicture(picture)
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
            // The bytes call caps at 10 MiB, the text read at 8 MB.
            return ("doc.badge.ellipsis", "Too large to preview", "Files over \(readBytes ? "10" : "8") MB aren't sent to your phone.", false)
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

    private func showPicture(_ picture: Picture) {
        let zoom = ZoomableImageView(image: picture.image)
        zoom.translatesAutoresizingMaskIntoConstraints = false
        zoom.accessibilityIdentifier = "file-viewer-image-scroll"
        let image = zoom.picture
        image.isAccessibilityElement = true
        image.accessibilityLabel = file.name
        image.accessibilityTraits = .image
        image.accessibilityIdentifier = "file-viewer-image"
        view.insertSubview(zoom, belowSubview: caption)
        caption.text = picture.caption
        caption.isHidden = false
        NSLayoutConstraint.activate([
            zoom.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            zoom.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            zoom.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            zoom.bottomAnchor.constraint(equalTo: caption.topAnchor, constant: -8),
        ])
        self.zoom = zoom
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
