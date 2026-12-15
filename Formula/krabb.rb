# Rendered by krabb-scripts/channels.py after each stable release.
class Krabb < Formula
  desc "Small, self-hosted agent for your terminal and chat apps"
  homepage "https://krabb.sh"
  version "0.1.1"
  license "Apache-2.0"

  on_macos do
    on_arm do
      url "https://github.com/krabblab/krabb/releases/download/v0.1.1/krabb-core-v0.1.1-aarch64-apple-darwin.tar.gz"
      sha256 "bf6870711866be8aa36cd7aca68b834f863ac3ea94ad2f39fad31029bf664949"
    end

    on_intel do
      url "https://github.com/krabblab/krabb/releases/download/v0.1.1/krabb-core-v0.1.1-x86_64-apple-darwin.tar.gz"
      sha256 "0a1557d1bc0aaaf3bb1168f2a2cf2c295edade91f76a4ae26cf10d969dac8373"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/krabblab/krabb/releases/download/v0.1.1/krabb-core-v0.1.1-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "171a9760c905f461fd21a0c3cc6728346e50a1be61be0c7a397a3c0a95a7778a"
    end

    on_intel do
      url "https://github.com/krabblab/krabb/releases/download/v0.1.1/krabb-core-v0.1.1-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "6e7d816d2eda76d7b7c87edc31b73c961a4e92f1b24d95b4ae10521d0276b6df"
    end
  end

  def install
    bin.install "bin/krabb", "bin/krabb-daemon"
    (share/"krabb/krabb.managed").write "{\"by\": \"Homebrew\", \"update\": \"brew upgrade krabb\"}\n"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/krabb --version")
  end
end
