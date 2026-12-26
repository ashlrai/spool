class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.26/spool-v0.1.26-aarch64-apple-darwin"
      sha256 "51475480739ed70804a21010fdddb0c9cc45bd5f97fa6a2264d1c027ac042c5f"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.26/spool-v0.1.26-x86_64-apple-darwin"
      sha256 "0b45d50bd7483d2fd77f5d2d7f823c07bd814ff842c6394ad81ad20f66b2cca1"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.26/spool-v0.1.26-aarch64-unknown-linux-gnu"
      sha256 "f2d30f057ff82ba2b28d1accfbedafad86afe89a5c7ed375c9d35cdb55036700"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.26/spool-v0.1.26-x86_64-unknown-linux-gnu"
      sha256 "6da4d95465c5544b43ce2b674e101c94cb0c625da198907f89fcb0fde423f8b8"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
