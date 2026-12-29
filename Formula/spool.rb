class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.51/spool-v0.1.51-aarch64-apple-darwin"
      sha256 "ef4bdf6bf5151400df5ac5cb7dc7d78d8743fa4d48dc88ae21102c9c113ea316"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.51/spool-v0.1.51-x86_64-apple-darwin"
      sha256 "17083391a16d1bc32c188b89e77c6d4377d88518ca54a02da009227dd2b0341c"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.51/spool-v0.1.51-aarch64-unknown-linux-gnu"
      sha256 "2ba04424f293ff91e3232e83e158b75d217e2c3ed9f3d1c5a178f3d4d2223ce4"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.51/spool-v0.1.51-x86_64-unknown-linux-gnu"
      sha256 "23b667db5a6509976ec2ad354d30f6f2c5230cb3b9699bf22d5606033c300a5d"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
