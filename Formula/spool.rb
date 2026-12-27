class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.29/spool-v0.1.29-aarch64-apple-darwin"
      sha256 "7067413378064d5018c8ee3d3043e2c6c32042420e8d6ef25446870e30b36dd9"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.29/spool-v0.1.29-x86_64-apple-darwin"
      sha256 "c21916d593774fb3502a7b194d4978e3f3d5b97b3f16c0d381764a74dc4c52c3"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.29/spool-v0.1.29-aarch64-unknown-linux-gnu"
      sha256 "4ac78b1d5a9394b09250a3c235fe44d3ac5bd273fcafbb7134c5983c2bde9c94"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.29/spool-v0.1.29-x86_64-unknown-linux-gnu"
      sha256 "5db6cef4cac78b9e5aa22a094d2dc61dfa689f1001436ae751360563e7074f4a"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
