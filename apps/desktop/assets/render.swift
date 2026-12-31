// swift assets/render.swift <in.svg> <out.png> <size>: draws an SVG as a PNG with a clear ground.
import WebKit
let a = CommandLine.arguments, size = Double(a[3])!
let app = NSApplication.shared; app.setActivationPolicy(.prohibited)
let scale = NSScreen.main?.backingScaleFactor ?? 1, side = size / scale
let w = WKWebView(frame: NSRect(x: 0, y: 0, width: side, height: side)); w.setValue(false, forKey: "drawsBackground")
let svg = try! Data(contentsOf: URL(fileURLWithPath: a[1])).base64EncodedString()
w.loadHTMLString("<style>*{margin:0}img{display:block;width:100vw;height:100vh}</style><img src='data:image/svg+xml;base64,\(svg)'>", baseURL: nil)
DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
  let c = WKSnapshotConfiguration(); c.afterScreenUpdates = true
  w.takeSnapshot(with: c) { img, err in
    guard let img else { print(err ?? "no picture"); exit(1) }
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size), pixelsHigh: Int(size), bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep); NSGraphicsContext.current!.imageInterpolation = .high
    img.draw(in: NSRect(x: 0, y: 0, width: size, height: size))
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: a[2])); exit(0)
  }
}
app.run()
