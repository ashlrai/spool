class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.36/spool-v0.1.36-aarch64-apple-darwin"
      sha256 "d19c0c2feaa605d90e6e9162c96e123fdbd194f35066dd12e2611fb8e17bf837"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.36/spool-v0.1.36-x86_64-apple-darwin"
      sha256 "d163ee29e886dc5991d480c560b2e25050cc8e19da0171bded24e846cca3a1e4"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.36/spool-v0.1.36-aarch64-unknown-linux-gnu"
      sha256 "8f4c00d4dbe77c648df84ba2abeff8e7df2a3c8848d0bab7b1ef2cdba7447d02"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.36/spool-v0.1.36-x86_64-unknown-linux-gnu"
      sha256 "81583bb1f9b8b0286a59577834fd586f1606c7b5074fca1b6e3dd2792b22b7ea"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
