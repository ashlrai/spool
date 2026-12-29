class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.53/spool-v0.1.53-aarch64-apple-darwin"
      sha256 "caacd19bceefec8502316ecb716ce9e8a932d24999672f05a41899660af9d127"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.53/spool-v0.1.53-x86_64-apple-darwin"
      sha256 "47f2f3629d729f57819c3a6eca77d4d4b3090103e9958c327ee3d31ad7dcbdc9"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.53/spool-v0.1.53-aarch64-unknown-linux-gnu"
      sha256 "73aedc19a44f16a231bb6665bff91224754e3b62bf3a8a4c7b982b94cf0a6509"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.53/spool-v0.1.53-x86_64-unknown-linux-gnu"
      sha256 "d57360bfa18e11101d51f357e9769399920ac1b7216b1c575ac681c92feac8f7"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
