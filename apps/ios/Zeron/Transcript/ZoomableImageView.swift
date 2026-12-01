import UIKit

/// A picture inside the file viewer: fitted to the screen, pinch to zoom, drag
/// to pan, double-tap to zoom in on a point (and again to fit). Light and dark
/// are the viewer's own background; the picture keeps its pixels.
final class ZoomableImageView: UIScrollView, UIScrollViewDelegate {
    private let imageView: UIImageView
    private let imageSize: CGSize
    /// The size the last fit was computed for: a rotation fits again.
    private var fittedFor = CGSize.zero
    private var wasFitted = true

    init(image: UIImage) {
        imageView = UIImageView(image: image)
        imageSize = image.size
        super.init(frame: .zero)
        delegate = self
        showsVerticalScrollIndicator = false
        showsHorizontalScrollIndicator = false
        contentInsetAdjustmentBehavior = .never
        decelerationRate = .fast
        bouncesZoom = true
        imageView.frame = CGRect(origin: .zero, size: imageSize)
        imageView.isUserInteractionEnabled = true
        addSubview(imageView)
        contentSize = imageSize
        let doubleTap = UITapGestureRecognizer(target: self, action: #selector(toggleZoom(_:)))
        doubleTap.numberOfTapsRequired = 2
        addGestureRecognizer(doubleTap)
    }

    required init?(coder: NSCoder) { fatalError() }

    /// The picture's own accessibility element.
    var picture: UIImageView { imageView }

    /// The zoom that shows the whole picture.
    private var fitScale: CGFloat {
        guard imageSize.width > 0, imageSize.height > 0, bounds.width > 0, bounds.height > 0 else { return 1 }
        return min(bounds.width / imageSize.width, bounds.height / imageSize.height)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if bounds.size != fittedFor, bounds.width > 0, bounds.height > 0 {
            let fit = fitScale
            let stayFitted = fittedFor == .zero || wasFitted
            fittedFor = bounds.size
            minimumZoomScale = fit
            // A small picture can still be looked at closely.
            maximumZoomScale = max(fit * 6, 4)
            if stayFitted {
                zoomScale = fit
            } else {
                zoomScale = min(max(zoomScale, minimumZoomScale), maximumZoomScale)
            }
        }
        center()
    }

    /// Keep a picture smaller than the screen in the middle of it.
    private func center() {
        let x = max(0, (bounds.width - contentSize.width) / 2)
        let y = max(0, (bounds.height - contentSize.height) / 2)
        let inset = UIEdgeInsets(top: y, left: x, bottom: y, right: x)
        if contentInset != inset { contentInset = inset }
    }

    func viewForZooming(in scrollView: UIScrollView) -> UIView? { imageView }

    func scrollViewDidZoom(_ scrollView: UIScrollView) {
        wasFitted = zoomScale <= minimumZoomScale * 1.001
        center()
    }

    @objc private func toggleZoom(_ tap: UITapGestureRecognizer) {
        if zoomScale > minimumZoomScale * 1.01 {
            setZoomScale(minimumZoomScale, animated: true)
            return
        }
        let target = min(max(minimumZoomScale * 3, 2), maximumZoomScale)
        let point = tap.location(in: imageView)
        let size = CGSize(width: bounds.width / target, height: bounds.height / target)
        zoom(to: CGRect(x: point.x - size.width / 2, y: point.y - size.height / 2, width: size.width, height: size.height), animated: true)
    }
}
