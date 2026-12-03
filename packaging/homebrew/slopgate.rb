class Slopgate < Formula
  desc "Deterministic Rust + tree-sitter diff gate catching AI coding slop with 0 LLM tokens"
  homepage "https://github.com/F0Rextasy/slopgate"
  version "0.3.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/F0Rextasy/slopgate/releases/download/v0.3.0/slopgate-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256_AARCH64_APPLE_DARWIN"
    end
    on_intel do
      url "https://github.com/F0Rextasy/slopgate/releases/download/v0.3.0/slopgate-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256_X86_64_APPLE_DARWIN"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/F0Rextasy/slopgate/releases/download/v0.3.0/slopgate-x86_64-unknown-linux-musl.tar.gz"
      sha256 "REPLACE_WITH_SHA256_X86_64_UNKNOWN_LINUX_MUSL"
    end
  end

  def install
    bin.install "slopgate"
  end

  test do
    assert_match "slopgate", shell_output("#{bin}/slopgate --version")
    assert_match "hollow-test", shell_output("#{bin}/slopgate rules")
  end
end
