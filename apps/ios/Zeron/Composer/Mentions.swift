import UIKit

struct Suggestion {
    let title: String
    let detail: String
    let symbol: String
    let pick: () -> Void
}

final class MentionSuggestions: UIView {
    private let card = Glass.surface(radius: 18)
    private let scroll = UIScrollView()
    private let stack = UIStackView()

    override init(frame: CGRect) {
        super.init(frame: frame)
        card.translatesAutoresizingMaskIntoConstraints = false
        card.clipsToBounds = true
        addSubview(card)
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.alwaysBounceVertical = false
        card.contentView.addSubview(scroll)
        stack.axis = .vertical
        stack.translatesAutoresizingMaskIntoConstraints = false
        scroll.addSubview(stack)
        let fits = scroll.heightAnchor.constraint(equalTo: stack.heightAnchor)
        fits.priority = .defaultHigh
        NSLayoutConstraint.activate([
            card.topAnchor.constraint(equalTo: topAnchor),
            card.leadingAnchor.constraint(equalTo: leadingAnchor),
            card.trailingAnchor.constraint(equalTo: trailingAnchor),
            card.bottomAnchor.constraint(equalTo: bottomAnchor),
            scroll.topAnchor.constraint(equalTo: card.contentView.topAnchor, constant: 4),
            scroll.leadingAnchor.constraint(equalTo: card.contentView.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: card.contentView.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: card.contentView.bottomAnchor, constant: -4),
            fits,
            scroll.heightAnchor.constraint(lessThanOrEqualToConstant: 286),
            stack.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
            stack.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
            stack.widthAnchor.constraint(equalTo: scroll.frameLayoutGuide.widthAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    private func clear() {
        stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        scroll.contentOffset = .zero
    }

    func show(note: String) {
        clear()
        let label = UILabel()
        label.text = note
        label.font = Fonts.ui(.sans, 14)
        label.textColor = Palette.tertiary
        label.accessibilityIdentifier = "mention-note"
        let row = UIStackView(arrangedSubviews: [label])
        row.isLayoutMarginsRelativeArrangement = true
        row.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 10, leading: 14, bottom: 10, trailing: 14)
        stack.addArrangedSubview(row)
    }

    func show(_ rows: [Suggestion]) {
        clear()
        for (i, row) in rows.enumerated() {
            var c = UIButton.Configuration.plain()
            c.image = UIImage(systemName: row.symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 13, weight: .medium))
            c.imagePadding = 10
            c.baseForegroundColor = Palette.text
            var title = AttributedString(row.title)
            title.font = Fonts.ui(.sansMedium, 15)
            c.attributedTitle = title
            c.titleLineBreakMode = .byTruncatingTail
            if !row.detail.isEmpty {
                var sub = AttributedString(row.detail)
                sub.font = Fonts.ui(.mono, 11.5)
                sub.foregroundColor = Palette.tertiary
                c.attributedSubtitle = sub
                c.subtitleLineBreakMode = .byTruncatingTail
            }
            c.titleAlignment = .leading
            c.contentInsets = NSDirectionalEdgeInsets(top: 8, leading: 14, bottom: 8, trailing: 14)
            let b = UIButton(configuration: c, primaryAction: UIAction { _ in row.pick() })
            b.contentHorizontalAlignment = .leading
            b.accessibilityIdentifier = "mention-\(i)"
            stack.addArrangedSubview(b)
        }
    }
}
