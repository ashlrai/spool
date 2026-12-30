class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.56/spool-v0.1.56-aarch64-apple-darwin"
      sha256 "7a4c561a2a6d5459a915fc1f88ed032d89acafb8ce3b9daef4926efc783bed52"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.56/spool-v0.1.56-x86_64-apple-darwin"
      sha256 "e9e93567bb2123a2acdeb6115687f747d8956af8236a3b6cf8526f663a287ec8"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.56/spool-v0.1.56-aarch64-unknown-linux-gnu"
      sha256 "cc50909fb239293e38107502e6aee67c90dbd2be545545b3926e85693b57b04f"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.56/spool-v0.1.56-x86_64-unknown-linux-gnu"
      sha256 "c897e18f864e977cb7e3e77840d581eb17d4f51a7287bebe4c7230548812a24d"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
