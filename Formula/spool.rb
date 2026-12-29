class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.49/spool-v0.1.49-aarch64-apple-darwin"
      sha256 "7b460906cd5b0db3a12697dd9e278b1f30816f6ef291ae160c910aa6e6877bb9"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.49/spool-v0.1.49-x86_64-apple-darwin"
      sha256 "7b00b8fb98de74d90f0ebd6519533632b47d8dbf5a374492e624bf1406b72c4d"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.49/spool-v0.1.49-aarch64-unknown-linux-gnu"
      sha256 "a43e1a2aaa059d005234e1f7354f65f7b34211780f9073fe7740ceaa2aae7452"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.49/spool-v0.1.49-x86_64-unknown-linux-gnu"
      sha256 "b1523e95f6987a37e43593530ecd24284944715b6259f79df6b0b20648354955"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
