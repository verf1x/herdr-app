use crate::*;

/// What a bridge can say of its agent, and no more.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Goal(Option<Box<goal::Goal>>),
    GoalControls,
    Suggestion(Box<goal::Suggestion>),
    /// A turn goes on: the agent began it, by itself or on a message.
    Began,
    Ended(End),
    /// The agent has nothing left to do: a message that waits may go.
    Rests,
    /// A message was written to the agent.
    Sent(Message),
    /// Codex starts a turn through its compaction API. No prompt was sent.
    Compacting {
        id: String,
    },
    /// The bridge wrote specifically into an existing turn. A simultaneous
    /// end cannot make this the beginning of a new one.
    Steered(Message),
    /// No receipt came. Retrying automatically could deliver twice.
    Unconfirmed {
        id: String,
    },
    /// The agent has a message; the name it gave to the turn it began.
    Taken {
        id: String,
        turn: Option<String>,
    },
    /// The agent did not take a message: it waits in the queue again.
    Unsent {
        id: String,
    },
    /// The agent can't begin: nothing goes to it until the person sends again.
    Refused(Problem),
    /// More words of a paragraph.
    Grew {
        id: String,
        thought: bool,
        more: String,
    },
    /// A paragraph that came whole.
    Said {
        id: String,
        thought: bool,
        text: String,
    },
    /// The answer is whole. If the agent goes on, that is no longer a part of it.
    Answered,
    /// A step began, or more is known of it.
    Step {
        id: String,
        act: Act,
        edits: Vec<Edit>,
    },
    /// The end of what a running step prints.
    Prints {
        id: String,
        more: String,
    },
    /// A snapshot while a command runs, or fields delivered after completion.
    /// Empty fields leave the existing result and its original end time alone.
    StepUpdate {
        id: String,
        act: Option<Act>,
        edits: Vec<Edit>,
        state: Option<StepState>,
        out: String,
        pictures: Vec<String>,
    },
    StepEnded {
        id: String,
        state: StepState,
        out: String,
        edits: Option<Vec<Edit>>,
        pictures: Vec<String>,
        answers: Vec<(String, String)>,
    },
    Job(Job),
    JobNow {
        id: String,
        now: String,
        tokens: Option<u64>,
    },
    /// It goes on after the turn.
    JobBack {
        id: String,
    },
    JobLog {
        id: String,
        log: String,
    },
    JobEnded {
        id: String,
        item: String,
        state: StepState,
        out: String,
        log: Option<String>,
    },
    /// A step of a sub-agent in the row `item`.
    Inner {
        item: String,
        inner: Inner,
    },
    InnerEnded {
        item: String,
        id: String,
        state: StepState,
    },
    Asked(Ask),
    /// Answered or withdrawn.
    Unasked {
        id: String,
    },
    Tasks(Vec<Task>),
    Context {
        used: u64,
        window: Option<u64>,
    },
    /// Changing the model invalidates the previous usage and capacity.
    ResetModel,
    /// The model that answers.
    Model(String),
    /// The agent's name of the conversation, for going on with it later.
    Session(String),
    Title(String),
    /// The agent forgot all and goes on in a new conversation.
    Cleared,
    Held(Hold),
    /// Whatever held the answer up has passed.
    Freed,
    Note(Note),
    /// Worth saying once in a conversation, however often the agent says it.
    NoteOnce(Note),
    /// The agent's program ended.
    Gone(Problem),
    /// Our question to the agent got its answer: the id of the question and why it was refused.
    Replied {
        id: String,
        error: Option<String>,
    },
    /// A message nobody here understands: after an update of the agent it tells what is missing.
    Unknown(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Done,
    /// By the person.
    Stopped,
    Broken(Problem),
}
