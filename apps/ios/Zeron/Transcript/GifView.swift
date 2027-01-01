import Accessibility
import ImageIO
import UIKit

final class GifView: UIImageView {
    private var playing: Task<Void, Never>?

    deinit { playing?.cancel() }

    func play(_ data: Data) {
        playing?.cancel()
        guard AccessibilitySettings.animatedImagesEnabled, let frames = GifFrames(data) else { return }
        playing = Task { @MainActor [weak self] in
            let clock = ContinuousClock()
            var index = 0
            var due = clock.now
            while !Task.isCancelled {
                guard self?.isOnScreen == true else {
                    guard self != nil else { return }
                    try? await Task.sleep(for: .milliseconds(250))
                    due = clock.now
                    continue
                }
                guard let frame = await frames.image(at: index) else { return }
                try? await clock.sleep(until: due)
                guard !Task.isCancelled else { return }
                self?.image = frame
                due = max(due, clock.now - .milliseconds(100)) + frames.delays[index]
                index = (index + 1) % frames.delays.count
            }
        }
    }

    private var isOnScreen: Bool {
        guard let window, UIApplication.shared.applicationState != .background else { return false }
        return convert(bounds, to: window).intersects(window.bounds)
            && sequence(first: self as UIView, next: \.superview).allSatisfy { !$0.isHidden }
    }
}

actor GifFrames {
    nonisolated let delays: [Duration]
    private let source: CGImageSource

    init?(_ data: Data) {
        guard let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary) else { return nil }
        let count = CGImageSourceGetCount(source)
        guard count > 1 else { return nil }
        self.source = source
        delays = (0..<count).map { index in
            let properties = CGImageSourceCopyPropertiesAtIndex(source, index, nil) as? [CFString: Any]
            let gif = properties?[kCGImagePropertyGIFDictionary] as? [CFString: Any]
            let seconds = gif?[kCGImagePropertyGIFUnclampedDelayTime] as? Double ?? 0
            return .seconds(seconds > 0.01 ? seconds : 0.1)
        }
    }

    func image(at index: Int) -> UIImage? {
        CGImageSourceCreateImageAtIndex(source, index, nil).flatMap { UIImage(cgImage: $0).preparingForDisplay() }
    }
}
