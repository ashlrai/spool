class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.50/spool-v0.1.50-aarch64-apple-darwin"
      sha256 "cd20d365ba04a7d6781ec8cb8ccb39d3571a3f00729155d928394ef798c6a259"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.50/spool-v0.1.50-x86_64-apple-darwin"
      sha256 "02d6d665cb3b2e2fbe980c9f0f925d49a2f55262f8656b0d572ffad3b7bb8bb9"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.50/spool-v0.1.50-aarch64-unknown-linux-gnu"
      sha256 "f995746ca47dec63361811f53b41a1a6b5e9d878c73facc9ee9240c513198a92"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.50/spool-v0.1.50-x86_64-unknown-linux-gnu"
      sha256 "5e011a6ad3b75b8cc84586fbe5765a9301f43d4f820e1ff84c6b2e2ca3e93268"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
