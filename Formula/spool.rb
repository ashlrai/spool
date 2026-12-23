class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.18/spool-v0.1.18-aarch64-apple-darwin"
      sha256 "4c2a6888eb258e73cca8719ee3128ae094f67cacc81b0a6f57623c591d597adf"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.18/spool-v0.1.18-x86_64-apple-darwin"
      sha256 "3b6f745a8419d90139edf08f3f1928ff4509080dd20351acd1463946a47d35a8"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.18/spool-v0.1.18-aarch64-unknown-linux-gnu"
      sha256 "93bd4bb8d439186ee844392747fd7bc3bbb0ea81bab36b122b86a64825690a73"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.18/spool-v0.1.18-x86_64-unknown-linux-gnu"
      sha256 "ddab15d082f2c58e4f2a429899d2da6b44212294a42874f2a12333edec6770c5"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
