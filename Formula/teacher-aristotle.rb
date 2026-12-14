# Install:
#   brew tap bakhod1r/teacher-aristotle https://github.com/bakhod1r/teacher-aristotle
#   brew trust bakhod1r/teacher-aristotle   (Homebrew 7 and newer)
#   brew install teacher-aristotle
class TeacherAristotle < Formula
  desc "Local mastery-learning studio with an AI tutor that keeps score"
  homepage "https://bakhod1r.github.io/teacher-aristotle/"
  url "https://github.com/bakhod1r/teacher-aristotle/archive/refs/tags/v0.6.1.tar.gz"
  sha256 "22d7771e9098cfe56aad035d9cee8beca94731a68bada2104c5cfa560787e6db"
  license "MIT"
  head "https://github.com/bakhod1r/teacher-aristotle.git", branch: "main"

  depends_on "rust" => :build

  def install
    system "cargo", "install", *std_cargo_args(path: "webapp-rs")
    # The agent skill, for people who also want the terminal tutor.
    (pkgshare/"skill").install Dir["teacher-aristotle/*"]
  end

  service do
    run [opt_bin/"teacher-aristotle-web", "--host", "127.0.0.1", "--port", "3847", "--short-url"]
    keep_alive crashed: true
    environment_variables PATH: std_service_path_env
    log_path var/"log/teacher-aristotle-web.log"
    error_log_path var/"log/teacher-aristotle-web.log"
  end

  def caveats
    <<~EOS
      Start the web studio and keep it running at login:
        brew services start teacher-aristotle
      or run it once in a terminal:
        teacher-aristotle-web --open
      Then open http://teacher-aristotle.localhost (with brew services), or
      http://teacher-aristotle.localhost:3847 (when started by hand without --short-url).
      After the first visit, typing "teacher-aristotle" in the address bar brings it back.

      Data is kept in ~/.teacher-aristotle and is not removed on uninstall.

      To use the agent skill with Claude Code:
        mkdir -p ~/.claude/skills/teacher-aristotle
        cp -R #{opt_pkgshare}/skill/. ~/.claude/skills/teacher-aristotle/
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/teacher-aristotle-web --version")
    assert_match "--port", shell_output("#{bin}/teacher-aristotle-web --help")
  end
end
