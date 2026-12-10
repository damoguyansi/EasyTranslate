// ScreenCaptureKit / apple-cf 的 Swift 桥接会 autolink `libswiftCompatibility56.a`。
// 完整 Xcode 的搜索路径在只装 Command Line Tools 的机器上不存在，这里补上 CLT 的 Swift 运行库目录。
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    for dir in [
        "/Library/Developer/CommandLineTools/usr/lib/swift/macosx",
        "/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx",
    ] {
        if std::path::Path::new(dir).is_dir() {
            println!("cargo:rustc-link-search=native={dir}");
        }
    }
}
