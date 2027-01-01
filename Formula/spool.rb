class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.61/spool-v0.1.61-aarch64-apple-darwin"
      sha256 "83a651aa7dcf05e727dd6ea609841f5a78c53bc1c6ab5be345432b4ec6e2d8ff"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.61/spool-v0.1.61-x86_64-apple-darwin"
      sha256 "8796db9bc835d2c81fb201cf61b12571ced69d53a36de85e8f9e9e331cd83fd6"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.61/spool-v0.1.61-aarch64-unknown-linux-gnu"
      sha256 "4c5d2447b53ac2ad557472f0ff3fc96fa3e049d6f694d16c603cfa6aaaf5eab3"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.61/spool-v0.1.61-x86_64-unknown-linux-gnu"
      sha256 "99e63c1d6de37a8ad9079b31ee84fb9cd7de3db2abca093b540d71cb249358a0"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
