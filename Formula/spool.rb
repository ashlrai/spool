class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.40/spool-v0.1.40-aarch64-apple-darwin"
      sha256 "5fa2e6933e5c49a114a1f2c6242b1c8c1974d719daddcf8b008f29639befadc8"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.40/spool-v0.1.40-x86_64-apple-darwin"
      sha256 "23613bfcfb5bac10530b255f6c5b61f3a96c477adb30e3baabe48d0132a995dd"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.40/spool-v0.1.40-aarch64-unknown-linux-gnu"
      sha256 "239b16ce919de9001339f094b30fa429ad1e8cf365a07bfd2da29f338b6d690b"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.40/spool-v0.1.40-x86_64-unknown-linux-gnu"
      sha256 "a688579061b18cf62bbc38da1ea4ee5a7bf5e86116e614317d661e9edf560041"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
