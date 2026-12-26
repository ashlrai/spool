class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.24/spool-v0.1.24-aarch64-apple-darwin"
      sha256 "570647589bd4a25c760b13dbc474d8dcbc2478ec08f150aa7e4adfc8a9c13acf"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.24/spool-v0.1.24-x86_64-apple-darwin"
      sha256 "d3ee503e3c463ab35f9aba69bfa740dcc09825d321c909ff687a327ffef7d093"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.24/spool-v0.1.24-aarch64-unknown-linux-gnu"
      sha256 "df32088de614610d8ac667eeb43c549f150424ca14d4341f5183f3094b83da51"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.24/spool-v0.1.24-x86_64-unknown-linux-gnu"
      sha256 "d5d1097603d560c24fc7af889165b8a7b868bf53f6b03ba95a032787007ddb8c"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
