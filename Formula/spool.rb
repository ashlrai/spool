class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.46/spool-v0.1.46-aarch64-apple-darwin"
      sha256 "b65d48ffe3ab27fc558d79ecaca245528182d2ae19dff4e5ed1309f72f65c47b"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.46/spool-v0.1.46-x86_64-apple-darwin"
      sha256 "d1e6756aa83214b0863e5ccd2655d956304c223c7b16eb8985840c898cc49239"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.46/spool-v0.1.46-aarch64-unknown-linux-gnu"
      sha256 "d57685ccfd26ee8d36cd9e16f0b44685b18cf34a5ae96e9bf20e67984ff69e7e"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.46/spool-v0.1.46-x86_64-unknown-linux-gnu"
      sha256 "c3151b9f58a7c6ad52d1360325f9d0d485301232e9ca3879e1127e01ac28bd75"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
