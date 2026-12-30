class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.55/spool-v0.1.55-aarch64-apple-darwin"
      sha256 "b118665e57971889fab016c0c3f85e38ad6093cf110eb2907db49cc250c98bed"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.55/spool-v0.1.55-x86_64-apple-darwin"
      sha256 "598c220fc97acfa13aa6523e1ab57ddce5cd04df0459329f607a7bb74af95008"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.55/spool-v0.1.55-aarch64-unknown-linux-gnu"
      sha256 "8647a4566a268985a42022132d5178920c66445a10ab9792153a65f2a16cfe4c"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.55/spool-v0.1.55-x86_64-unknown-linux-gnu"
      sha256 "14fda30be4e03fa9da704b16065e633e4af906d5928121112c5de635b85e792e"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
