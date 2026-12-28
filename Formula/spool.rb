class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.38/spool-v0.1.38-aarch64-apple-darwin"
      sha256 "d04fbe38bd2a249773962d8f4a78a5cd91f69499e7ea92fe62b067659b242589"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.38/spool-v0.1.38-x86_64-apple-darwin"
      sha256 "b04d2632c209b98e093bb603a2e2d50136ddbd64346000932f1d4fe75fd64455"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.38/spool-v0.1.38-aarch64-unknown-linux-gnu"
      sha256 "4bd68eda01f366026868984f64911d0843d537abbb52bccaf427a3cd3865ba34"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.38/spool-v0.1.38-x86_64-unknown-linux-gnu"
      sha256 "0c3ef82ec1b95c37ff02bb3c976bcf5f0a9b70b2aedb09a9deb928f4a13cd363"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
