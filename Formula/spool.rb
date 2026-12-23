class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/ashlrai/spool"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.13/spool-v0.1.13-aarch64-apple-darwin"
      sha256 "59c1380aef16ad59b6275f914a167f07556c9ede9e29675ba3f339189206e3a7"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.13/spool-v0.1.13-x86_64-apple-darwin"
      sha256 "91d81c9ec2051c29139a8232e9c98541d63fe8ebe79447461c75cd2540493770"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.13/spool-v0.1.13-aarch64-unknown-linux-gnu"
      sha256 "7f7ec5227df93803bc1cf6465efc62b36df0bb23ca568456d09c4466ae8bf1d5"
    end
    on_intel do
      url "https://github.com/ashlrai/spool/releases/download/v0.1.13/spool-v0.1.13-x86_64-unknown-linux-gnu"
      sha256 "688dc3067c788b9e3dd1b61e6fee19a5de90ca9aa538f96a90d29a88a6c031ef"
    end
  end

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/spool --version")
  end
end
