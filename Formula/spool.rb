class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.35/spool-v0.1.35-aarch64-apple-darwin"
      sha256 "7ee3051709a968c61001cfffe15c24e6801816b1c144b18857f3dc2a225e1d74"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.35/spool-v0.1.35-x86_64-apple-darwin"
      sha256 "b801ce19df3244ac92e505564db2d8b40d9dfb4a908af67ef819ae87b06e8d78"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.35/spool-v0.1.35-aarch64-unknown-linux-gnu"
      sha256 "d651d2fc13607e84543050aebe5442062ce2f5b4416f11f7db939c8dfb58610b"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.35/spool-v0.1.35-x86_64-unknown-linux-gnu"
      sha256 "40aabcad1cb8a98da2b08e05dfd57245c4f30e045f1267b21c6115d5ae405fcc"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
