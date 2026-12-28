class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.39/spool-v0.1.39-aarch64-apple-darwin"
      sha256 "6e9283fcaefc7cbfd334582a8821b9233b577a2d41ba74bf3721b53ed15f94a1"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.39/spool-v0.1.39-x86_64-apple-darwin"
      sha256 "0ae96b84e782b9bcf5b75ed837e18e8e6ed56328be80435ef339e2dd1f1c747c"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.39/spool-v0.1.39-aarch64-unknown-linux-gnu"
      sha256 "422d506da67b52c7aac375a14a8555239cb8fb775457315de2734cdb72e17f61"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.39/spool-v0.1.39-x86_64-unknown-linux-gnu"
      sha256 "b4ca7d32c3f5bf6b5a1aab67738666c5ff4c96aa5f17f52905399adc1e61c049"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
