class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.62/spool-v0.1.62-aarch64-apple-darwin"
      sha256 "ac06dabef2acf5a7f7e139921996e5a0f9a1e6224b2e8f4bcef86ea5686a3f0e"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.62/spool-v0.1.62-x86_64-apple-darwin"
      sha256 "8c4606d08b9e7e0ed8a7c88cd7c8fc4629326d156e3279224bdd4cbd8edcef68"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.62/spool-v0.1.62-aarch64-unknown-linux-gnu"
      sha256 "38ae3171dfb2d2e28b0d0188e57b5c727b667f010db146c6f60f96343d94eb3c"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.62/spool-v0.1.62-x86_64-unknown-linux-gnu"
      sha256 "1770ed3a44b424e9bc02b93f5ade57cd1897d1cb1a1d212e5efd3c1d29514a77"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
