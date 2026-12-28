class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.37/spool-v0.1.37-aarch64-apple-darwin"
      sha256 "47b0f908e0e2a686f815ad5b8915363e9d028bff0af3978b68fbe2b3a2a0cfb5"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.37/spool-v0.1.37-x86_64-apple-darwin"
      sha256 "d99b2bfb165628466a43562c5b92654e23f5511e4ca161eb041e380ff17bd687"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.37/spool-v0.1.37-aarch64-unknown-linux-gnu"
      sha256 "8442903a692bdbf221f080e16b20351f755c2479581888c56d179e5dbf97cf8d"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.37/spool-v0.1.37-x86_64-unknown-linux-gnu"
      sha256 "7312930870e92c253e7979da57c3a7dd6c17affc59760ffdbaaefff347e767b3"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
