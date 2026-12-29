class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.47/spool-v0.1.47-aarch64-apple-darwin"
      sha256 "7d3a3d08491284fda161ea8a319d9e801b5c8e054aac4b1cb7307b2a781b3a54"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.47/spool-v0.1.47-x86_64-apple-darwin"
      sha256 "120c6d888eb17956caf50a053c80831dfe6faa6ac49a8dd6c85337e1bfee62e4"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.47/spool-v0.1.47-aarch64-unknown-linux-gnu"
      sha256 "e96a2fc8883c917aa1936ebde15f86cfa3d5bc1af826c4b68f55cc4a6d8f7f4f"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.47/spool-v0.1.47-x86_64-unknown-linux-gnu"
      sha256 "0e1a1e87da7fa94137980f0c102b8454385d0f04abfc88de86926a390e1c51c5"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
