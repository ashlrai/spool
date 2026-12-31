class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.60/spool-v0.1.60-aarch64-apple-darwin"
      sha256 "21c8285603090e5187ca825029366f917e8ec13c37e36b0636e38ed7917d8280"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.60/spool-v0.1.60-x86_64-apple-darwin"
      sha256 "369c94402e02a7d281d983367658b4481272f3000dccce01e8db84901f3e0140"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.60/spool-v0.1.60-aarch64-unknown-linux-gnu"
      sha256 "dd4e69ac2c38f0c9a20b802bff4a140c6867adbacfd6ad2e6b6ea7d75fafdf02"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.60/spool-v0.1.60-x86_64-unknown-linux-gnu"
      sha256 "344934fca3b57ac36d4b7f1972f8d4e1a00ed3f54b48d554c06bbb66df6b2f0c"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
