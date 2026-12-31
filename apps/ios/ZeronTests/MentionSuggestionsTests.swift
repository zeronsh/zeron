import XCTest
@testable import Zeron

final class MentionSuggestionsTests: XCTestCase {
    @MainActor
    func testLongListsKeepEveryRowSeparate() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        let controller = UIViewController()
        window.rootViewController = controller
        window.isHidden = false
        defer { window.isHidden = true }
        let composer = ComposerBar()
        composer.translatesAutoresizingMaskIntoConstraints = false
        controller.view.addSubview(composer)
        NSLayoutConstraint.activate([
            composer.leadingAnchor.constraint(equalTo: controller.view.leadingAnchor, constant: 12),
            composer.trailingAnchor.constraint(equalTo: controller.view.trailingAnchor, constant: -12),
            composer.bottomAnchor.constraint(equalTo: controller.view.bottomAnchor, constant: -330),
        ])
        composer.invocationSearch = { query, _ in
            (0..<(query.isEmpty ? 60 : 3)).map {
                let detail = $0 % 3 == 0 ? "" : String(repeating: "A long description ", count: 10)
                return InvocationMatch(kind: .command, token: "/command-\($0)", detail: detail, link: "")
            }
        }

        for (typed, count) in [("/", 60), ("/co", 3), ("/", 60), ("$", 60), ("$co", 3), ("$", 60)] {
            composer.textView.text = typed
            composer.textView.selectedRange = NSRange(location: typed.utf16.count, length: 0)
            composer.textViewDidChange(composer.textView)
            try await Task.sleep(for: .milliseconds(600))
            controller.view.layoutIfNeeded()

            let rows = rowFrames(in: controller.view)
            XCTAssertEqual(rows.count, count, "rows after typing \(typed)")
            let flat = rows.filter { $0.height < 30 }
            XCTAssertTrue(flat.isEmpty, "\(flat.count) of \(rows.count) rows are squashed after typing \(typed)")
            for (row, next) in zip(rows, rows.dropFirst()) {
                XCTAssertGreaterThanOrEqual(next.minY, row.maxY - 0.5)
            }
        }
    }

    @MainActor
    private func rowFrames(in root: UIView) -> [CGRect] {
        var rows: [CGRect] = []
        func collect(_ view: UIView) {
            if view is UIButton, view.accessibilityIdentifier?.hasPrefix("mention-") == true {
                rows.append(view.convert(view.bounds, to: root))
            }
            view.subviews.forEach(collect)
        }
        collect(root)
        return rows
    }
}
