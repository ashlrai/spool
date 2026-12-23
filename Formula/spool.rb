class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.10/spool-v0.1.10-aarch64-apple-darwin"
      sha256 "817f947398d567fca1925cd2781c6ee1dced8d95d804da34b03a79df2d28c12c"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.10/spool-v0.1.10-x86_64-apple-darwin"
      sha256 "7930e20491e444df0cdf0d42c4c771e392b704379448c3fc716f82ab42442542"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.10/spool-v0.1.10-aarch64-unknown-linux-gnu"
      sha256 "acebb791f04ac41e4324ba057e1e4c275b400c6d6dfb5becdd46164c2b0147fc"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.10/spool-v0.1.10-x86_64-unknown-linux-gnu"
      sha256 "de50419326f816ae40ad22f3d6078fde4416e7c94005d49acdd0e22fbf727793"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
