class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.52/spool-v0.1.52-aarch64-apple-darwin"
      sha256 "7d52988153f93947f8748e5829c320b2b19e1580de7f5911c84ee0dcaec2bdff"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.52/spool-v0.1.52-x86_64-apple-darwin"
      sha256 "4c1a6d5c51323982743dacd23d7300c1516f35fe492b64efa16627cee83e4653"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.52/spool-v0.1.52-aarch64-unknown-linux-gnu"
      sha256 "7f2e12aa37abe7ef690f735747c44d5c64d7807f27631b3c0b5ec68dc04ea188"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.52/spool-v0.1.52-x86_64-unknown-linux-gnu"
      sha256 "4774158f674b6e376bdbf8e00009809e9543620d86336d1afe47636763f379ad"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
