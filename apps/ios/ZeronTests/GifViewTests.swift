import ImageIO
import UniformTypeIdentifiers
import XCTest
@testable import Zeron

final class GifViewTests: XCTestCase {
    private func gif(_ colors: [UIColor], delay: Double) -> Data {
        let data = NSMutableData()
        let out = CGImageDestinationCreateWithData(data, UTType.gif.identifier as CFString, colors.count, nil)!
        for color in colors {
            let frame = UIGraphicsImageRenderer(size: CGSize(width: 8, height: 8)).image { context in
                color.setFill()
                context.fill(CGRect(x: 0, y: 0, width: 8, height: 8))
            }
            let timing = [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFUnclampedDelayTime: delay]]
            CGImageDestinationAddImage(out, frame.cgImage!, timing as CFDictionary)
        }
        XCTAssertTrue(CGImageDestinationFinalize(out))
        return data as Data
    }

    @MainActor
    func testPlaysOnScreenAndRestsWhenHidden() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        window.isHidden = false
        defer { window.isHidden = true }
        let row = UIView(frame: CGRect(x: 0, y: 0, width: 50, height: 50))
        let view = GifView(frame: row.bounds)
        row.addSubview(view)
        window.addSubview(row)

        func changes(during time: Duration) async throws -> Int {
            var seen = 0
            var last = view.image
            let end = ContinuousClock.now + time
            while ContinuousClock.now < end {
                try await Task.sleep(for: .milliseconds(5))
                if view.image !== last { seen += 1 }
                last = view.image
            }
            return seen
        }

        view.play(gif([.red, .green, .blue], delay: 0.05))
        let shown = try await changes(during: .seconds(1))
        XCTAssertTrue((12...22).contains(shown), "\(shown) frames in a second at 20 a second")

        row.isHidden = true
        try await Task.sleep(for: .milliseconds(100))
        let hidden = try await changes(during: .milliseconds(400))
        XCTAssertEqual(hidden, 0)

        row.isHidden = false
        try await Task.sleep(for: .milliseconds(300))
        let again = try await changes(during: .milliseconds(400))
        XCTAssertGreaterThan(again, 3)
    }

    func testAPictureWithOneFrameIsNotAnAnimation() {
        XCTAssertNil(GifFrames(gif([.red], delay: 0.05)))
        XCTAssertNil(GifFrames(Data("not a gif".utf8)))
    }
}
