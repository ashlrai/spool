class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.32/spool-v0.1.32-aarch64-apple-darwin"
      sha256 "7fb80bb1e29a28215b0a63fd4dad669444293f90a6edff9d7a858d6aee7425c1"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.32/spool-v0.1.32-x86_64-apple-darwin"
      sha256 "0336f1074edb0eac34ff45d646166fb6ec5940619a7627d9eeadf40e79f483fd"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.32/spool-v0.1.32-aarch64-unknown-linux-gnu"
      sha256 "1b28cbf200537c6f7e330b7e7ffd820d743ed40a25494be082c299f9a6fa08ab"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.32/spool-v0.1.32-x86_64-unknown-linux-gnu"
      sha256 "c4ea0c914e131acd0962159153018f57f64236cf1595513ca094108dfd17e76b"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
