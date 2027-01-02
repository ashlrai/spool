//! All that Spool says about what waits for a person, one row for each kind. Every
//! surface shows these words, so a question reads the same wherever it is answered.
//!
//! Whoever reads a question knows the work, but not how Spool calls its states. So it
//! is about the work, each answer says what follows from it, and there is a line for
//! doing nothing at all. It says only what the code does.

/// `{work}` is the work by its name, or how many of it for a question about several.
/// `{it}` and `{is}` go with that. `{cost}` is what the last tries took and `{cause}` what
/// broke, where that is known.
pub(super) struct Words {
    /// The kind, and behind a dot which case of it.
    pub of: &'static str,
    /// The question. Nothing where a source says it, since it knows more.
    pub ask: &'static str,
    /// Why a person has to say it.
    pub why: &'static str,
    /// The best one first.
    pub answers: &'static [Way],
    /// Why the first one is the best.
    pub best: &'static str,
    /// What happens without an answer.
    pub nothing: &'static str,
    /// What several of it are called, where one answer can be for all of them.
    pub several: &'static str,
}

pub(super) struct Way {
    /// The answer. A star stands for all whose names a source gives, and "text" for
    /// words of the person.
    pub id: &'static str,
    /// Nothing where the source says it.
    pub label: &'static str,
    /// What follows from it.
    pub then: &'static str,
    /// What to say afterwards. Nothing where a person only looks at something, or where
    /// the source says it.
    pub done: &'static str,
}

const fn way(id: &'static str, label: &'static str, then: &'static str, done: &'static str) -> Way {
    Way {
        id,
        label,
        then,
        done,
    }
}

const CANCEL: Way = way(
    "cancel",
    "Cancel {it}",
    "Nobody does this work, and nothing of it is used.",
    "You canceled {work}.",
);
const NOT_NOW: Way = way(
    "go",
    "Not now",
    "It all stays as it is.",
    "You left it as it is.",
);
const GOES_ON: &str = "If you do nothing, it goes on without your answer.";
const NO_AGENT: &str = "If you do nothing, no agent begins this work.";
const YOURSELF: Way = way(
    "yourself",
    "You decide",
    "It decides within what it may already do, and says how.",
    "The agent decides this itself.",
);
const ANSWERED: &str = "Your answer went to the agent.";

#[rustfmt::skip]
pub(super) const WORDS: &[Words] = &[
    // Work that did not end as it should.
    Words { of: "failed", several: "jobs",
        ask: "No agent could finish {work}. Try again?",
        why: "Every try failed its check or used up its budget. Only you know whether you still want it.",
        answers: &[
            way("again", "Try {it} again", "An agent starts over as soon as one is free.{cost}", "An agent tries {work} again."),
            way("go", "Drop {it}", "Nothing is lost, since no change was made. You find {it} under Work, Failed.", "You dropped {work}."),
            way("open", "See what happened", "Each try, and whether its check passed.", ""),
            way("text", "Say what should change", "An agent starts over with your words.", "An agent tries {work} again, with your words."),
        ],
        best: "It comes first because the work is still missing.",
        nothing: "If you do nothing, this question goes away after a week and the work stays undone." },
    Words { of: "plan", several: "",
        ask: "", why: "",
        answers: &[
            way("again", "Try it again", "An agent does this step again, and the plan goes on once it has passed.", "An agent tries {work} again."),
            way("go", "Leave it", "The plan stays where it is. What passed can land.", "You left the plan as it is."),
            way("open", "See what happened", "Each try, and whether its check passed.", ""),
            way("text", "Say what should change", "An agent does this step again with your words, and the plan goes on once it has passed.", "An agent tries {work} again, with your words."),
        ],
        best: "It comes first because more work waits behind it.",
        nothing: "If you do nothing, the plan stays where it is." },
    Words { of: "plan.behind", several: "",
        ask: "", why: "",
        answers: &[
            way("again", "Try it again", "An agent starts over as soon as one is free, and the others go on once it has passed.{cost}", "An agent tries {work} again."),
            way("go", "Leave it", "The others wait until you cancel them or have it tried again.", "You left {work} as it is."),
            way("open", "See what happened", "Each try, and whether its check passed.", ""),
            way("text", "Say what should change", "An agent starts over with your words, and the others go on once it has passed.", "An agent tries {work} again, with your words."),
        ],
        best: "It comes first because more work waits behind it.",
        nothing: "If you do nothing, the others wait." },
    Words { of: "plan.clash", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "See the job", "It names the changes that it needs, and what does not fit.", ""),
            CANCEL,
        ],
        best: "It comes first because the work can still go on.",
        nothing: NO_AGENT },
    Words { of: "plan.files", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "Which steps passed, and what changed.", ""),
            way("cancel", "Drop the plan", "Nobody does the rest. What passed can still land.", "You dropped the plan."),
        ],
        best: "It comes first because dropping the plan is not the only way.",
        nothing: "If you do nothing, the plan waits." },
    Words { of: "plan.over", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "Which steps passed, and what they cost.", ""),
            way("go", "Leave it", "What passed can land. A new plan does the rest.", "You left the plan as it is."),
        ],
        best: "It comes first because only a new plan can do the rest.",
        nothing: "If you do nothing, the plan stays where it is." },
    Words { of: "review", several: "changes",
        ask: "Is {work} good now?",
        why: "You sent it back, and an agent made it again. Only you know whether it is what you meant.",
        answers: &[
            way("go", "It is good", "It stays under Changes, ready to use.", "You said that {work} {is} good."),
            way("open", "See the change", "Every line that is new or gone.", ""),
            way("text", "Say what should still change", "An agent makes it once more with your words.", "An agent makes {work} again, with your words."),
        ],
        best: "It comes first because all its checks pass.",
        nothing: "If you do nothing, this question goes away after a week. The change stays." },
    Words { of: "held", several: "jobs",
        ask: "The check of {work} broke. Try again?",
        why: "The check itself did not run through, so nobody knows whether the change is good.{cause}",
        answers: &[
            way("retry", "Try again", "The next agent with room goes on with {it}.", "{work} {is} in line again."),
            CANCEL,
        ],
        best: "It comes first because the change may be good already.",
        nothing: "If you do nothing, the work waits." },
    Words { of: "held.asked", several: "jobs",
        ask: "The question about {work} is gone. Try again?",
        why: "An agent asked something and went no further, and nobody can answer that now. The next one asks again if it has to.",
        answers: &[
            way("retry", "Try again", "The next agent with room goes on with {it}.", "{work} {is} in line again."),
            CANCEL,
        ],
        best: "It comes first because nothing else keeps the work waiting.",
        nothing: "If you do nothing, the work waits." },
    Words { of: "held.sandbox", several: "jobs",
        ask: "The sandbox for checks does not start. Try {work} again?",
        why: "No check runs without it, so nothing was checked. Repair it first. `spool doctor` says what is wrong with it.",
        answers: &[
            way("retry", "I repaired it", "The next agent with room goes on with {it}.", "{work} {is} in line again."),
            CANCEL,
            way("open", "See what Spool tries", "The small program that has to run in it.", ""),
        ],
        best: "It comes first because no job can pass before that.",
        nothing: "If you do nothing, the work waits." },
    Words { of: "held.start", several: "jobs",
        ask: "The check of {work} cannot run. Try again?",
        why: "It has to run before an agent begins, so nobody has begun.{cause}",
        answers: &[
            way("retry", "Try again", "An agent begins once the check runs.", "{work} {is} in line again."),
            CANCEL,
        ],
        best: "It comes first because nothing else keeps the work waiting.",
        nothing: "If you do nothing, the work waits." },
    Words { of: "request", several: "",
        ask: "", why: "",
        answers: &[
            way("yes", "Give it to an agent", "It becomes a job with your own mission, its files and its checks.", "It is a job now."),
            way("go", "No", "Nobody does it here. What was written there stays.", "You left it."),
            way("open", "Read it there", "All that was said about it.", ""),
        ],
        best: "It comes first because somebody asked where you told Spool to look.",
        nothing: NO_AGENT },
    Words { of: "gap", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "Open the project", "What people wrote there.", ""),
            way("go", "I looked", "You are not asked about that time again.", "Spool goes on from there."),
        ],
        best: "",
        nothing: "If you do nothing, no agent hears of what was asked for then." },
    Words { of: "passing", several: "",
        ask: "", why: "",
        answers: &[
            way("again", "I changed its check, so try again", "It becomes a new job with the mission as that file has it now.", "It is a new job now."),
            way("go", "Leave it", "Nobody does it here. What was written there stays.", "You left it."),
            way("open", "See which check it needs", "An example that fails until somebody did the work.", ""),
        ],
        best: "It comes first because somebody asked for it and nobody did it.",
        nothing: NO_AGENT },
    Words { of: "stale", several: "jobs",
        ask: "Cancel {work}?",
        why: "It was approved for the pool as it was, and only you can approve it again.",
        answers: &[
            CANCEL,
            way("go", "Leave {it}", "It stays in the list, and no agent takes it.", "You left {work} as it was."),
        ],
        best: "It comes first because no agent takes it as it is.",
        nothing: NO_AGENT },
    Words { of: "unclear", several: "",
        ask: "Has the agent of {work} stopped?",
        why: "Its call broke off. Only somebody at the computer can see whether it still works.",
        answers: &[
            way("stopped", "It stopped, so give this job up", "The job ends, and its place is free for others.", "You gave {work} up."),
        ],
        best: "Press it only once you see that nothing works on it any more.",
        nothing: "If you do nothing, the job goes on by itself once the time of that call is up." },
    Words { of: "changed", several: "",
        ask: "Put back a file that {work} needs.",
        why: "Its check needs the file as it was, and Spool does not touch your files.",
        answers: &[
            way("retry", "I put it back", "The next agent with room goes on with it.", "{work} {is} in line again."),
            CANCEL,
            way("open", "See which file it is", "It says what changed since the job was added.", ""),
        ],
        best: "It comes first because the work can go on after it.",
        nothing: "If you do nothing, the work waits." },
    Words { of: "mode", several: "",
        ask: "Start the agents the way {work} began?",
        why: "They may do something else now, and only you give them permissions.",
        answers: &[
            way("open", "Start the agents", "You choose what they may do before they start.", ""),
            CANCEL,
        ],
        best: "It comes first because the work goes on where it stopped.",
        nothing: "If you do nothing, the work waits." },

    // What an agent asks. The question and its choices are its own words.
    Words { of: "question.waits", several: "",
        ask: "", why: "",
        answers: &[
            way("*", "", "It goes on with this.", ANSWERED),
            YOURSELF,
            way("text", "", "It goes on with your words.", ANSWERED),
        ],
        best: "",
        nothing: "If you do nothing, this job waits. All others go on." },
    Words { of: "question.meanwhile", several: "",
        ask: "", why: "",
        answers: &[
            way("*", "", "Its next call hears this.", ANSWERED),
            YOURSELF,
            way("text", "", "Its next call hears your words.", ANSWERED),
        ],
        best: "",
        nothing: GOES_ON },
    Words { of: "question.loop", several: "",
        ask: "", why: "",
        answers: &[
            way("*", "", "The next request begins with this.", "Your answer comes first in the next request."),
            YOURSELF,
            way("text", "", "The next request begins with your words.", "Your answer comes first in the next request."),
        ],
        best: "",
        nothing: GOES_ON },
    Words { of: "question.ended", several: "",
        ask: "", why: "",
        answers: &[
            way("*", "", "An agent does the job again with this.", "An agent does the job again with your answer."),
            way("agreed", "", "It did it this way already, so nobody starts again.", "You agree with what the job brought."),
            way("go", "", "What the job brought stays.", "You left it as it is."),
            way("text", "", "An agent does the job again with your words.", "An agent does the job again with your answer."),
        ],
        best: "",
        nothing: "If you do nothing, what the job brought stays." },
    Words { of: "decision", several: "",
        ask: "", why: "",
        answers: &[
            way("*", "", "It goes on with this.", ANSWERED),
            YOURSELF,
            way("text", "", "It goes on with your words.", ANSWERED),
        ],
        best: "",
        nothing: "If you do nothing, this job waits. All others go on." },
    Words { of: "question.mate", several: "",
        ask: "", why: "",
        answers: &[
            way("*", "", "Spool sends it this in Messages.", ANSWERED),
            YOURSELF,
            way("text", "", "Spool sends it your words in Messages.", ANSWERED),
        ],
        best: "",
        nothing: "If you do nothing, it waits. All others go on." },
    Words { of: "question.elsewhere", several: "",
        ask: "", why: "",
        answers: &[
            way("*", "", "It reads this when it asks again.", ANSWERED),
            YOURSELF,
            way("text", "", "It reads your words when it asks again.", ANSWERED),
        ],
        best: "",
        nothing: GOES_ON },
    Words { of: "step", several: "",
        ask: "", why: "",
        answers: &[
            way("yes", "", "Spool does it at once.", "Done, as the leader asked."),
            way("go", "", "Nothing changes.", "You said no to the leader."),
        ],
        best: "It comes first because the leader would do it.",
        nothing: "If you do nothing, the leader's offer ends after a day." },
    Words { of: "message", several: "",
        ask: "", why: "",
        answers: &[
            way("done", "", "It gets no answer.", "You read this message."),
            way("text", "", "It gets your words.", ANSWERED),
        ],
        best: "",
        nothing: "If you do nothing, it waits." },

    // Nobody works on what waits.
    Words { of: "moved", several: "",
        ask: "This factory was moved. Write its new place into its pool file?",
        why: "What it starts is still looked for in its old folder, so no agent can work.",
        answers: &[way("write", "Write it", "Nothing else in the file changes. The app asks once about the changed file.", "The pool file names the new place now.")],
        best: "",
        nothing: NO_AGENT },
    Words { of: "paused", several: "",
        ask: "", why: "",
        answers: &[
            way("resume", "", "Agents with room begin at once.", "New jobs start again."),
            way("go", "", "The queue stays paused.", "The queue stays paused."),
        ],
        best: "It comes first because work waits.",
        nothing: NO_AGENT },
    Words { of: "start", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "You see what they may do before they start.", ""),
            NOT_NOW,
        ],
        best: "It comes first because work waits.",
        nothing: NO_AGENT },
    Words { of: "off", several: "",
        ask: "", why: "",
        answers: &[
            way("*", "", "It takes this work as soon as it is free.", "It takes this work next."),
            NOT_NOW,
        ],
        best: "",
        nothing: NO_AGENT },
    Words { of: "allow", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "You see who may work, and what that can cost.", ""),
            way("*", "", "It works until its provider refuses it, and that can cost money.", "It takes this work next."),
            NOT_NOW,
        ],
        best: "It comes first because work waits.",
        nothing: NO_AGENT },
    Words { of: "nobody", several: "",
        ask: "Add an agent that can do {work}?",
        why: "It needs one that you do not have here.",
        answers: &[
            way("open", "Connect an account", "You choose a plan, a key or a computer.", ""),
            CANCEL,
        ],
        best: "It comes first because somebody wanted this work.",
        nothing: NO_AGENT },
    Words { of: "oversized", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "See the job", "How large it is, and how much each agent takes.", ""),
            CANCEL,
            way("go", "Leave it", "It waits until a route has room for it, and you are not asked again.", "You left {work} as it was."),
        ],
        best: "",
        nothing: NO_AGENT },
    Words { of: "failing", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "What it does now, and since when.", ""),
            way("stop", "", "Spool tries no more until you start it again.", "Spool does not try this any more."),
        ],
        best: "",
        nothing: "If you do nothing, Spool keeps trying." },
    Words { of: "failing.off", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "What is missing, and the line that starts it again.", ""),
            way("stop", "", "Nothing starts by itself until you ask for it again.", "Nothing is kept going any more."),
        ],
        best: "",
        nothing: "If you do nothing, it stays off." },
    Words { of: "schedule", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "What it does now, and since when.", ""),
            NOT_NOW,
        ],
        best: "",
        nothing: "If you do nothing, it adds no job." },
    Words { of: "blind", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "What it does now, and since when.", ""),
            NOT_NOW,
        ],
        best: "",
        nothing: "If you do nothing, no agent that it does not find gets work." },
    Words { of: "proxy", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "What it does now, and since when.", ""),
            NOT_NOW,
        ],
        best: "",
        nothing: "If you do nothing, it goes on once that proxy answers again." },
    Words { of: "unreadable", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "It says which one it is.", ""),
            way("go", "", "Nothing is deleted.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, all other work goes on." },

    // Accounts, keys and this computer.
    Words { of: "unread", several: "",
        ask: "See why nobody can read what is left of your accounts.",
        why: "Spool asks every minute, and nothing useful comes back.{cause}",
        answers: &[way("open", "See the accounts", "What each of them says, and when it was last read.", "")],
        best: "",
        nothing: "If you do nothing, no new work starts until one can be read." },
    Words { of: "disk", several: "",
        ask: "", why: "",
        answers: &[way("open", "", "The largest folders. Nothing is deleted without you.", "")],
        best: "",
        nothing: "If you do nothing, no new work starts there." },
    Words { of: "mac", several: "",
        ask: "", why: "",
        answers: &[way("go", "", "Agents work without other apps.", "Agents do without other apps.")],
        best: "",
        nothing: "If you do nothing, agents work without other apps." },
    Words { of: "signin", several: "",
        ask: "", why: "",
        answers: &[
            way("signin", "", "Its agents work again after it.", ""),
            way("open", "", "It says what to type in a terminal.", ""),
            way("done", "", "Spool looks whether it worked.", ""),
            way("off", "", "Its agents get no work until you turn them on again.", "Its agents are off."),
        ],
        best: "",
        nothing: "If you do nothing, its agents rest, and others do what they can." },
    Words { of: "signin.key", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "Spool keeps the new key. The next call shows whether it works.", ""),
            way("done", "", "Spool looks whether it works.", ""),
            way("off", "", "Its agents get no work until you turn them on again.", "Its agents are off."),
        ],
        best: "",
        nothing: "If you do nothing, its agents rest, and others do what they can." },
    Words { of: "strays", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "`spool pool --use NAME=80%` and `spool pool --off NAME` do that.", ""),
            way("go", "", "Spool uses all of them as the pool file says.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, Spool uses what you wanted to keep." },

    Words { of: "signin.soon", several: "",
        ask: "", why: "",
        answers: &[
            way("signin", "", "Its agents go on without a break.", ""),
            way("open", "", "It says what to type in a terminal.", ""),
            way("go", "", "You are asked again once it has ended.", "You are asked again once it has ended."),
        ],
        best: "",
        nothing: "If you do nothing, its agents rest once it has ended." },
    Words { of: "credit", several: "",
        ask: "", why: "",
        answers: &[
            way("came", "", "Its agents work with it from now on.", "Spool counts on the new credit."),
            way("open", "", "Type the number from its page.", ""),
            way("go", "", "You are asked again tomorrow.", "You are asked again tomorrow."),
        ],
        best: "",
        nothing: "If you do nothing, its agents rest." },
    Words { of: "page", several: "",
        ask: "", why: "",
        answers: &[
            way("read", "", "Spool opens the page in Google Chrome and reads the number.", ""),
            way("open", "", "What this Mac has to allow first.", ""),
            way("go", "", "Spool goes by the last number.", "Spool goes by the last number."),
        ],
        best: "",
        nothing: "If you do nothing, Spool goes by the last number." },
    Words { of: "ends.reset", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "Only there can it be used.", ""),
            way("go", "", "You are not asked about this one again.", "You are not asked about this reset again."),
        ],
        best: "",
        nothing: "If you do nothing, it is gone after its last day." },
    Words { of: "ends.credit", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "You enter its key, and agents use the rest.", ""),
            way("go", "", "What is left is lost.", "You let this credit end."),
        ],
        best: "",
        nothing: "If you do nothing, what is left is lost." },
    Words { of: "ends.unused", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "You choose one that can use this account.", ""),
            way("go", "", "What is left is lost.", "You let this credit end."),
        ],
        best: "",
        nothing: "If you do nothing, what is left is lost." },
    Words { of: "ends.duet", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "One message or one label is enough.", ""),
            way("go", "", "The next week brings a new one.", "You let this week's credit end."),
        ],
        best: "",
        nothing: "If you do nothing, what is left is lost." },

    // Other people, and what goes out.
    Words { of: "proposal", several: "",
        ask: "", why: "",
        answers: &[way("open", "", "You see it all before you say yes or no.", "")],
        best: "",
        nothing: "If you do nothing, it is not used." },
    Words { of: "outbox", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "You see the text before it goes out.", ""),
            way("go", "", "Nobody gets it.", "Your message was not sent."),
        ],
        best: "",
        nothing: "If you do nothing, nobody gets it." },
    Words { of: "closed", several: "pull requests",
        ask: "Leave {work} closed?",
        why: "Somebody closed it without a merge, and only they know why.",
        answers: &[
            way("go", "Leave {it} closed", "What is in it goes out again with the next change that lands.", "{work} {is} still closed."),
            way("open", "Open {it}", "You can open it again on GitHub.", ""),
        ],
        best: "It comes first because somebody closed it on purpose.",
        nothing: "If you do nothing, it stays closed." },
    Words { of: "idea", several: "",
        ask: "", why: "",
        answers: &[
            way("*", "", "It goes first there.", "It goes first in that area."),
            way("text", "Name another area", "It goes first there.", "It goes first in that area."),
            way("drop", "Drop it", "Nobody does it.", "You dropped your idea."),
        ],
        best: "",
        nothing: "If you do nothing, nobody begins with it. All else goes on." },
    Words { of: "idea.part", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "See what came of it", "Each change that was tried, and why it did not land.", ""),
            way("drop", "Drop the rest", "What has landed stays.", "You dropped the rest of your idea."),
        ],
        best: "",
        nothing: "If you do nothing, what has landed stays, and the rest waits." },
    Words { of: "session", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "Open it", "The page of its maker, where you can answer.", ""),
            way("go", "Leave it", "It waits until its time is over.", "You left it as it is."),
        ],
        best: "It comes first because its time runs out.",
        nothing: "If you do nothing, it ends without an answer." },
    Words { of: "session.stop", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "Open it", "The page of its maker, where you can stop it.", ""),
            way("ended", "It has ended", "Its place is free for the next one.", "Spool gives its place to the next one."),
            way("go", "Leave it", "It can go on until it ends by itself.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, it can go on and use your plan." },
    Words { of: "release", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "What GitHub said.", ""),
            way("go", "", "Spool keeps trying.", "Spool keeps trying."),
        ],
        best: "",
        nothing: "If you do nothing, Spool keeps trying." },
    Words { of: "release.out", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "What GitHub said.", ""),
            way("go", "", "Spool keeps trying.", "Spool keeps trying."),
        ],
        best: "",
        nothing: "If you do nothing, Spool keeps trying." },
    Words { of: "release.rewritten", several: "",
        ask: "", why: "",
        answers: &[
            way("anew", "Begin it anew", "Spool makes its branch from what is there now, with its own changes that were never there.", "Spool begins its branch anew."),
            way("go", "Not now", "Nothing goes out to GitHub until then.", "You left it as it is."),
        ],
        best: "It comes first because what was taken out stays out with it.",
        nothing: "If you do nothing, no change goes out to GitHub." },
    Words { of: "loop", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "Each check that fails.", ""),
            way("go", "", "The loop lands nothing until they pass.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, no improvement lands." },
    Words { of: "loop.aside", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "The commit, and each check that fails.", ""),
            way("go", "", "The loop goes on without it until the next one.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, the loop goes on without it." },
    Words { of: "loop.part", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "What its tests said last, and what an agent tried.", ""),
            way("go", "", "That part waits until they pass.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, that part gets no more work." },
    Words { of: "red", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "How long it has failed, and which check.", ""),
            way("go", "", "The loop keeps repairing it.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, the loop keeps repairing it." },
    Words { of: "red.stopped", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "How long it has failed, and which check.", ""),
            way("go", "", "It stays open until the loop works again.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, it stays open. Nobody repairs it before the loop works again." },
    Words { of: "branch", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "How long it has failed, and what the agent said.", ""),
            way("go", "", "Spool looks at it every five minutes, but asks no agent again.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, what the loop sends there fails the same." },
    Words { of: "slow", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "How long each part of the way takes.", ""),
            way("go", "", "You are not asked about this part again.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, your changes wait as long as now." },
    Words { of: "slow.budget", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "Which issues and ideas are in line.", ""),
            way("go", "", "They wait until you raise the budget.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, they stay in line." },

    Words { of: "mate.refused", several: "",
        ask: "", why: "",
        answers: &[way("resume", "", "Do this once that is repaired. Spool sends what waits.", "What waited went out.")],
        best: "",
        nothing: "If you do nothing, it gets no work from Spool. All others go on." },
    Words { of: "mate.silent", several: "",
        ask: "", why: "",
        answers: &[way("resume", "", "Spool hands it the next issue with your label.", "It gets work again.")],
        best: "",
        nothing: "If you do nothing, it gets no work before it leaves a sign on GitHub." },
    Words { of: "mate.asks", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "Its words stand there, and it reads what you write below them.", ""),
            way("go", "", "It goes from this list. A new question comes back.", "You answered it."),
        ],
        best: "",
        nothing: "If you do nothing, it waits. All others go on." },
    Words { of: "mate.writes", several: "",
        ask: "", why: "",
        answers: &[way("go", "", "Answer it in Messages first. A new question comes back.", "You answered it.")],
        best: "",
        nothing: "If you do nothing, it waits. All others go on." },
    Words { of: "mate.closed", several: "",
        ask: "", why: "",
        answers: &[
            way("look", "", "Do this once the app may read them.", "Spool looked for answers."),
            way("go", "", "Spool goes by what it leaves on GitHub, and does not ask again.", "GitHub is enough."),
        ],
        best: "",
        nothing: "If you do nothing, Spool goes by what it leaves on GitHub." },
    Words { of: "stranger", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "The change on GitHub, where you can let it land or close it.", ""),
            way("go", "", "It stays open, and you hear of it again once something is added to it.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, it stays open and does not land." },
    Words { of: "stranger.astray", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "The change on GitHub. Revert is at the end of its page.", ""),
            way("go", "", "It stays in that branch.", "You left it where it landed."),
        ],
        best: "",
        nothing: "If you do nothing, it stays in that branch." },
    Words { of: "maintainer", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "The request on GitHub, where you can answer. While your agents work, Spool looks there once an hour.", ""),
            way("go", "", "It stays as it is, and you hear of it again once something is added to it.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, they wait for you." },
    Words { of: "maintainer.no", several: "",
        ask: "", why: "",
        answers: &[
            way("on", "", "Spool takes open issues there again, and answers what people say to your requests.", "It goes on there."),
            way("leave", "", "Nothing of yours goes there any more, until you say so.", "You left it alone."),
        ],
        best: "",
        nothing: "If you do nothing, nothing goes there." },

    // Programs on this computer.
    Words { of: "outgrown", several: "",
        ask: "", why: "",
        answers: &[way("open", "", "See what can be updated.", "")],
        best: "",
        nothing: "If you do nothing, the affected agents wait." },
    Words { of: "install", several: "",
        ask: "", why: "",
        answers: &[way("install", "", "It starts once nobody needs the old one.", "")],
        best: "",
        nothing: "If you do nothing, Spool stays as it is." },
    Words { of: "updater", several: "",
        ask: "", why: "",
        answers: &[
            way("open", "", "The Updates page shows what is installed and what is out.", ""),
            way("go", "", "It stays at the old version.", "You left it as it is."),
        ],
        best: "",
        nothing: "If you do nothing, it stays at the old version." },
    Words { of: "restart", several: "",
        ask: "", why: "",
        answers: &[way("restart", "", "It closes and opens again with the update.", "")],
        best: "",
        nothing: "If you do nothing, it stays at the old version." },
    Words { of: "restart.tried", several: "",
        ask: "", why: "",
        answers: &[way("restart", "", "It closes and opens again with the update.", "")],
        best: "",
        nothing: "If you do nothing, it stays at the old version." },
    Words { of: "policy", several: "",
        ask: "", why: "",
        answers: &[
            way("approve", "", "Spool does this by itself again.", "Spool does this again."),
            way("open", "", "What it does, and when.", ""),
            way("go", "", "Spool does none of it by itself.", "You left it off."),
        ],
        best: "",
        nothing: "If you do nothing, it stays off." },
    Words { of: "script", several: "",
        ask: "", why: "",
        answers: &[way("go", "", "It stays as you wrote it.", "You kept your own version.")],
        best: "",
        nothing: "If you do nothing, yours stays." },

    // Only the app and a phone say this. The list has nothing to say before.
    Words { of: "pool", several: "",
        ask: "", why: "",
        answers: &[way("open", "", "Agents work by the new file from then on.", "")],
        best: "",
        nothing: "If you do nothing, you can look, and nothing starts from here." },
];

const NONE: Words = Words {
    of: "",
    ask: "",
    why: "",
    answers: &[],
    best: "",
    nothing: "",
    several: "",
};

/// The row of a case. None is missing, or a test fails.
pub(super) fn of(case: &str) -> &'static Words {
    let row = WORDS.iter().find(|words| words.of == case);
    debug_assert!(row.is_some(), "{case} has no words");
    row.unwrap_or(&NONE)
}

/// Whether all that is asked and said of this kind stands here. Then nothing in it is from
/// somebody else but `{cause}`.
pub(super) fn own(kind: &str) -> bool {
    let of = |words: &&Words| words.of.split('.').next() == Some(kind);
    let mut rows = WORDS.iter().filter(of).peekable();
    rows.peek().is_some() && rows.all(|words| !words.ask.is_empty() && !words.why.is_empty())
}

impl Words {
    pub fn way(&self, id: &str) -> Option<&'static Way> {
        let named = |name: &str| self.answers.iter().find(|way| way.id == name);
        named(id).or_else(|| named("*"))
    }
}

/// What a person calls a job. A name of several tries is the name of the work.
pub(super) fn work(job: &str) -> String {
    let (name, tries) = job.rsplit_once("-r").unwrap_or((job, ""));
    let again = !tries.is_empty() && tries.bytes().all(|b| b.is_ascii_digit());
    let name = if again { name } else { job };
    if name.starts_with("find-") {
        return "a repair that Spool found".into();
    }
    let mut name = name.replace(['-', '_'], " ");
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    format!("“{name}”")
}

/// A text with these in their places.
pub(super) fn fill(text: &str, with: &[(&str, &str)]) -> String {
    let mut parts = text.split('{');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (name, rest) = part.split_once('}').unwrap_or((part, ""));
        let said = with.iter().find(|(known, _)| *known == name);
        debug_assert!(said.is_some(), "nobody said {name} for {text}");
        out += said.map_or("", |(_, said)| said);
        out += rest;
    }
    // It can begin with what it is about.
    let first = out.chars().next().map_or(0, char::len_utf8);
    out[..first].to_uppercase() + &out[first..]
}
