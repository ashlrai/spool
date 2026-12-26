class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.25/spool-v0.1.25-aarch64-apple-darwin"
      sha256 "1777f1542c614a783a68600eea7716954be9597f921bfc0945757fd4c1634411"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.25/spool-v0.1.25-x86_64-apple-darwin"
      sha256 "374f2f2bda854a9951d0fa1c7b976f8362f307282e68021b0bbcdf6fb28eff55"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.25/spool-v0.1.25-aarch64-unknown-linux-gnu"
      sha256 "597a91e77cf7e7f987f526cdd0bca1c8c32c6a5c0edf44d915d8ac1ceb2bf99d"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.25/spool-v0.1.25-x86_64-unknown-linux-gnu"
      sha256 "4c774219f6f3718fbe654d31b4d817c35195b65aed31db23909f2cfe8c5c1fc1"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
