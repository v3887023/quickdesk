import AVFoundation

/// AppKit mouse coordinates and the aspect-fit rectangle are measured in points.
func remoteCoordinates(_ point: CGPoint, in bounds: CGRect, remoteSize: CGSize) -> (Int, Int)? {
    guard remoteSize.width > 0, remoteSize.height > 0, bounds.width > 0, bounds.height > 0 else { return nil }
    let fit = AVMakeRect(aspectRatio: remoteSize, insideRect: bounds)
    let x = (point.x - fit.minX) * remoteSize.width / fit.width
    let y = (point.y - fit.minY) * remoteSize.height / fit.height
    return (Int(min(remoteSize.width - 1, max(0, x))), Int(min(remoteSize.height - 1, max(0, y))))
}
