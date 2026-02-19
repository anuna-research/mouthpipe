class Mouthpipe < Formula
  desc "On-device speech-to-text for macOS — hold a key, speak, release, text appears at cursor"
  homepage "https://codeberg.org/anuna/mouthpipe"
  url "https://codeberg.org/anuna/mouthpipe/releases/download/v0.1.0/mouthpipe-v0.1.0-aarch64-apple-darwin.tar.gz"
  sha256 "PLACEHOLDER"
  license "MIT"

  depends_on :macos
  depends_on arch: :arm64

  def install
    bin.install "mouthpipe"
  end

  def caveats
    <<~EOS
      mouthpipe requires:

      1. Accessibility permission (System Settings > Privacy & Security > Accessibility)
         Grant access to your terminal app (Terminal.app or iTerm2).

      2. Microphone permission
         Granted automatically on first recording.

      3. Whisper model (~1.5 GB, downloaded on first run)
         Stored at ~/.mouthpipe/models/ggml-large-v3-turbo.bin

      Run `mouthpipe` to start, then hold right ⌘ to record.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/mouthpipe --version")
  end
end
