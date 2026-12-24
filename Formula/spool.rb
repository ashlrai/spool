class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.22/spool-v0.1.22-aarch64-apple-darwin"
      sha256 "643af2820d21bd2f7498f472b802f9fc8afa181bd323f06f87a544aeb2c37d93"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.22/spool-v0.1.22-x86_64-apple-darwin"
      sha256 "a31871b0b8133caf2597448a3f775a3bc886146a710bf1cb2a611ec3fd7c4774"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.22/spool-v0.1.22-aarch64-unknown-linux-gnu"
      sha256 "6aaa36182c89fad4ed5494eff6fe216a709c0e55e95be6050d1dfc7c606b3e0a"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.22/spool-v0.1.22-x86_64-unknown-linux-gnu"
      sha256 "b9772e4d290208093bc930993dd935402fc3a489308ca2dd42e4290403375239"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
