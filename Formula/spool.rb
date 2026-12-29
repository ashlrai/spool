class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.44/spool-v0.1.44-aarch64-apple-darwin"
      sha256 "007c23d71344cdaac77e8a79fe1d528bc1580684c9a973709d6255719bbf058d"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.44/spool-v0.1.44-x86_64-apple-darwin"
      sha256 "9af2a2db6a4597d97af51125d8d951ebd03ab6f7d0e9766f2c270d2175b9209e"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.44/spool-v0.1.44-aarch64-unknown-linux-gnu"
      sha256 "19b7596f63363f071a31bfbf8a11e72e70c2a3fc508d84550e584c5b484a2c6b"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.44/spool-v0.1.44-x86_64-unknown-linux-gnu"
      sha256 "4ab9f59738a1a0ae45fe9871c54b569915644d37e05fe09cd24aa9399b2c1bf3"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
