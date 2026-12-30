class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.58/spool-v0.1.58-aarch64-apple-darwin"
      sha256 "b38b440ac0195ce680ca27174069a18a5c0af826d51a573950bc221355abbd4e"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.58/spool-v0.1.58-x86_64-apple-darwin"
      sha256 "910ccda598a164c90a3bb03b8de3612482b99c162bb1d6528a4b6da6bcf6ecdf"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.58/spool-v0.1.58-aarch64-unknown-linux-gnu"
      sha256 "5b22159020ffeab2bde249f16bdc657049b239ee9c930a89701c0e1788bb8c9e"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.58/spool-v0.1.58-x86_64-unknown-linux-gnu"
      sha256 "e2d8e5044fadf9ec70a5a835f5da5c3270daa24d1c9547a5b957f8b44a890290"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
