class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.34/spool-v0.1.34-aarch64-apple-darwin"
      sha256 "94154b682401d21b99f291aa226ab5da199b6ad176406d546da915e8d245dad9"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.34/spool-v0.1.34-x86_64-apple-darwin"
      sha256 "3f2d1df72ca84e5577a0d67cf71b24e1d74057d9d892a776308265803fea001d"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.34/spool-v0.1.34-aarch64-unknown-linux-gnu"
      sha256 "c41d97af448ea7194fbca40f486a3fa9d0b43d86c3d0cd6ed661b7836cbbb506"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.34/spool-v0.1.34-x86_64-unknown-linux-gnu"
      sha256 "8c36c4e7972e21fb588999e0d6d075bc29d4ad67dea92031906d1956ef543d97"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
