class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.57/spool-v0.1.57-aarch64-apple-darwin"
      sha256 "50b1d7de9c9deb8d946479d7f59aab38068d4eec6e4706ce91031d61c7887cb5"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.57/spool-v0.1.57-x86_64-apple-darwin"
      sha256 "c1452b6ec11fdb3ce25e041d35c8c94dfcd07de462ac20cab0d591258aff19af"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.57/spool-v0.1.57-aarch64-unknown-linux-gnu"
      sha256 "db6140b2f0e8e506449595b37aa6140ac9a0868d089fc432a2963eff84be0df5"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.57/spool-v0.1.57-x86_64-unknown-linux-gnu"
      sha256 "2c82f111f5d0a6140c10d1e496a7150b9ecabe76e5d5c889e96cd03078bb56bc"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
