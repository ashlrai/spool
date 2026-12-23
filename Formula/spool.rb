class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.11/spool-v0.1.11-aarch64-apple-darwin"
      sha256 "eb63f15ab06c2b306dd3798dd67e20c2042e85b28b61589a64feeba1155671d3"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.11/spool-v0.1.11-x86_64-apple-darwin"
      sha256 "a2016b8f72f514753ab5691a579680b6f789798edd0f3741ab113ee636bcfb2b"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.11/spool-v0.1.11-aarch64-unknown-linux-gnu"
      sha256 "f81ed093d8e47830fa6952fbbfe4d6aa6775ea3773e5967e4f41195003f9fb7c"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.11/spool-v0.1.11-x86_64-unknown-linux-gnu"
      sha256 "7573ad3a4401d18654b2203274515c954fcd156753fa58618395b706c1197f06"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
