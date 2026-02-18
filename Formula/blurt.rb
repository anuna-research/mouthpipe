class Blurt < Formula
  desc "On-device speech-to-text for macOS — hold a key, speak, release, text appears at cursor"
  homepage "https://github.com/anuna-02/blurt"
  url "https://github.com/anuna-02/blurt/releases/download/v0.1.0/blurt-v0.1.0-aarch64-apple-darwin.tar.gz"
  sha256 "PLACEHOLDER"
  license "MIT"

  depends_on :macos
  depends_on arch: :arm64

  def install
    bin.install "blurt"
  end

  def caveats
    <<~EOS
      blurt requires:

      1. Accessibility permission (System Settings > Privacy & Security > Accessibility)
         Grant access to your terminal app (Terminal.app or iTerm2).

      2. Microphone permission
         Granted automatically on first recording.

      3. Whisper model (~1.5 GB, downloaded on first run)
         Stored at ~/.blurt/models/ggml-large-v3-turbo.bin

      Run `blurt` to start, then hold right ⌘ to record.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/blurt --version")
  end
end
