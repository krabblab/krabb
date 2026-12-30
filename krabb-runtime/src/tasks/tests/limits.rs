//! A long task reads the pages of a book one by one and then reports. Its scripted model only
//! knows what a request shows it, so it finishes only when no step loses the work before it.

use super::*;

const PAGES: usize = 6;

/// `file_read` answers with the page it was asked for, and `file_write` counts its writes.
const TOOLS: &str = r#"
import json, pathlib, sys
root = pathlib.Path(sys.argv[1])
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request:
        continue
    method, params = request.get('method'), request.get('params')
    if method == 'visible':
        method, params = params['method'], params['params']
    result = {}
    if method == 'hello':
        result = {'protocol':{'major':0,'minor':1},'id':'tools','version':'0.1.0',
                  'capabilities':['tool']}
    elif method == 'tools/list':
        text = {'type':'string'}
        result = {'tools':[
            {'name':'file_read','description':'Read.','schema':{
                'type':'object','properties':{'path':text}}},
            {'name':'file_write','description':'Write.','schema':{
                'type':'object','properties':{'path':text,'text':text}}}]}
    elif method == 'file_read':
        name = pathlib.Path(params['path']).name
        body = 'word ' * 4000 if name.startswith('large') else ''
        result = {'text':'content-of-' + name.removeprefix('large-') + body + '; end of ' + name}
    elif method == 'file_write':
        with (root / 'writes').open('a') as output:
            output.write(pathlib.Path(params['path']).name + '\n')
        result = {'text':'content-of-' + pathlib.Path(params['path']).name}
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
    if method == 'shutdown':
        break
"#;

/// The model. MODE says what it does when only the checkpoint is left, and what it works with.
const MODEL: &str = r#"
import json, pathlib, sys, time
root, mode, window = pathlib.Path(sys.argv[1]), sys.argv[2], int(sys.argv[3])
usage, pages = int(sys.argv[4]), int(sys.argv[5])
def tool(name, args):
    return {'kind':'tool','name':name,'args':args}
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request:
        continue
    method = request.get('method')
    result = {}
    if method == 'hello':
        result = {'protocol':{'major':0,'minor':1},'id':'fixture','version':'0.1.0',
                  'capabilities':['model','context'] if window else ['model']}
    elif method == 'model.info':
        result = {'window':{'tokens':window,'output':2048}}
    elif method == 'generate':
        params = request['params']
        seen = json.dumps(params['messages'])
        tools = [item['name'] for item in params['tools']]
        ending = tools == ['task_checkpoint']
        with (root / 'requests.jsonl').open('a') as output:
            output.write(json.dumps({'ending':ending, 'seen':seen}) + '\n')
        done = 0
        while f'content-of-{done + 1}.txt' in seen or f'learned-{done + 1};' in seen:
            done += 1
        if ending and mode == 'hang' and not (root / 'hung').exists():
            (root / 'hung').touch()
            time.sleep(60)
        if ending and mode in ['text', 'repeat', 'write-text', 'wander']:
            events, text = [], 'I am still thinking.'
        elif ending and mode == 'invalid':
            events, text = [tool('task_checkpoint', {'state':'continue','summary':' '})], ''
        elif ending and mode == 'stubborn':
            events, text = [tool('file_read', {'path':'9.txt'})], ''
        elif ending:
            learned = ' '.join(f'learned-{page + 1};' for page in range(done))
            events, text = [tool('task_checkpoint',
                {'state':'continue','summary':'Pages read. ' + learned})], ''
        elif mode == 'wander':
            events, text = [tool('file_read', {'path':f'{len(seen)}.txt'})], ''
        elif (mode == 'large' and done == pages and 'with result `' in seen
              and 'from the earlier result' not in seen):
            first = seen.split('with result `')[1].split('`')[0]
            events, text = [tool('task_read', {'result':first,'offset':20000})], ''
        elif mode == 'large' and done < pages:
            events, text = [tool('file_read', {'path':f'large-{done + 1}.txt'})], ''
        elif mode == 'repeat':
            events, text = [tool('file_read', {'path':'1.txt'})], ''
        elif done == pages:
            events, text = [tool('task_checkpoint',
                {'state':'complete','summary':'Done.','message':'The whole book is read.'})], ''
        elif mode == 'many':
            events, text = [tool('file_read', {'path':f'{page + 1}.txt'})
                            for page in range(done, pages)], ''
        else:
            name = 'file_write' if mode.startswith('write') or mode == 'hang' else 'file_read'
            events, text = [tool(name, {'path':f'{done + 1}.txt'})], ''
        result = {'text':text,'stop':'tool' if events else 'stop','events':events}
        if usage:
            result.update(input=usage, output=100)
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
    if method == 'shutdown':
        break
"#;

struct Book {
    fixture: Fixture,
    provider: Arc<Live>,
}

/// How a book is read: what the model does at a limit, the window it reports, if any, the input
/// it counts for each call, and the pages there are.
struct Reading {
    mode: &'static str,
    window: usize,
    usage: usize,
    pages: usize,
}

impl Default for Reading {
    fn default() -> Self {
        Self { mode: "save", window: 0, usage: 0, pages: PAGES }
    }
}

impl Book {
    async fn new(reading: Reading, change: impl Fn(&mut Config)) -> Self {
        let mut fixture = super::operations::fixture();

        change(&mut fixture.context.config);
        fixture.context.plugins.config = Arc::new(fixture.context.config.clone());

        let home = fixture.context.home.to_str().unwrap().to_owned();
        let tools = Process::start_with("python3", ["-u", "-c", TOOLS, &home]).await.unwrap();

        let model = Process::start_with(
            "python3",
            [
                "-u",
                "-c",
                MODEL,
                &home,
                reading.mode,
                &reading.window.to_string(),
                &reading.usage.to_string(),
                &reading.pages.to_string(),
            ],
        )
        .await
        .unwrap();

        fixture.context.plugins.insert(Live::new(tools)).await;
        fixture.context.plugins.insert(Live::new(model)).await;

        let provider = fixture.context.plugins.get("fixture").await.unwrap();

        Self { fixture, provider }
    }

    /// Runs the task until it reaches STATUS and its message is out, and returns the message.
    async fn run(&self, status: TaskStatus) -> String {
        let worker = self.fixture.start();

        self.fixture
            .until(|store| {
                let task = &store.tasks[&self.fixture.id];

                task.status == status && task.notice.is_none()
            })
            .await;

        self.fixture.stop(worker).await;

        let _ = self.provider.stop().await;
        let store = self.fixture.context.sessions.lock().unwrap();

        store.sessions[&self.fixture.origin].messages.last().unwrap().content[0].render()
    }

    fn requests(&self) -> Vec<Value> {
        fs::read_to_string(self.fixture.context.home.join("requests.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn endings(&self) -> usize {
        self.requests().iter().filter(|request| request["ending"] == true).count()
    }

    fn steps(&self) -> u64 {
        self.fixture.context.sessions.lock().unwrap().tasks[&self.fixture.id].step
    }

    fn writes(&self) -> String {
        fs::read_to_string(self.fixture.context.home.join("writes")).unwrap_or_default()
    }
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    fs::create_dir_all(to).unwrap();

    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());

        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn rounds(steps: usize) -> impl Fn(&mut Config) {
    move |config| config.limits.steps = steps
}

#[tokio::test]
async fn a_task_longer_than_its_steps_saves_where_it_stands_and_finishes() {
    let book = Book::new(Reading::default(), rounds(2)).await;

    assert_eq!(book.run(TaskStatus::Completed).await, "The whole book is read.");

    // Two pages for each step, whose third call is the checkpoint, and then the report.

    assert_eq!(book.steps(), 4);
    assert_eq!(book.endings(), 3);
}

#[tokio::test]
async fn a_useless_answer_at_the_limit_loses_no_work() {
    for mode in ["text", "invalid", "stubborn"] {
        let book = Book::new(Reading { mode, ..Reading::default() }, rounds(2)).await;

        assert_eq!(book.run(TaskStatus::Completed).await, "The whole book is read.", "{mode}");
        assert_eq!(book.steps(), 4, "{mode}");
    }
}

#[tokio::test]
async fn a_step_ends_before_a_call_that_its_tokens_no_longer_cover() {
    let book = Book::new(Reading { usage: 5_000, ..Reading::default() }, |config| {
        config.limits.turn_tokens = Some(24_000);
        config.limits.reply_tokens = 256;
    })
    .await;

    assert_eq!(book.run(TaskStatus::Completed).await, "The whole book is read.");
    assert!(book.steps() > 1);

    let text = &book.requests().into_iter().find(|request| request["ending"] == true).unwrap();

    assert!(text["seen"].as_str().unwrap().contains("24000 tokens (`limits.turn_tokens`)"));

    // A step never spends more than its budget: four calls of 5,100 tokens fit.
    let sizes = book
        .requests()
        .split_inclusive(|request| request["ending"] == true)
        .map(<[Value]>::len)
        .collect::<Vec<_>>();

    assert!(sizes.iter().all(|calls| calls * 5_100 <= 24_000), "{sizes:?}");
}

#[tokio::test]
async fn the_window_of_the_model_decides_how_much_a_step_may_use() {
    // Six calls of 60,000 tokens go far beyond 128,000, and fit twice a window of 400,000.
    let large = Reading { window: 400_000, usage: 60_000, ..Reading::default() };
    let book = Book::new(large, |_| {}).await;

    book.run(TaskStatus::Completed).await;

    assert_eq!((book.steps(), book.endings()), (1, 0));

    let small = Reading { window: 65_536, usage: 60_000, ..Reading::default() };
    let book = Book::new(small, |_| {}).await;

    book.run(TaskStatus::Completed).await;

    assert!(book.steps() > 1);
}

#[tokio::test]
async fn more_calls_than_a_step_allows_run_in_the_next_one() {
    let reading = Reading { mode: "many", pages: TOOL_CALLS + 2, ..Reading::default() };
    let book = Book::new(reading, |_| {}).await;

    assert_eq!(book.run(TaskStatus::Completed).await, "The whole book is read.");
    assert_eq!(book.steps(), 2);
}

#[tokio::test]
async fn no_change_runs_twice_whatever_the_model_answers_at_the_limit() {
    for mode in ["write", "write-text"] {
        let book = Book::new(Reading { mode, ..Reading::default() }, rounds(2)).await;

        assert_eq!(book.run(TaskStatus::Completed).await, "The whole book is read.");
        assert_eq!(book.writes(), "1.txt\n2.txt\n3.txt\n4.txt\n5.txt\n6.txt\n");
    }
}

#[tokio::test]
async fn a_restart_during_the_checkpoint_loses_nothing_and_repeats_nothing() {
    let mut book = Book::new(Reading { mode: "hang", ..Reading::default() }, rounds(2)).await;
    let hung = book.fixture.context.home.join("hung");
    let worker = book.fixture.start();

    tokio::time::timeout(Duration::from_secs(30), async {
        while !hung.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    // What a crash leaves is the saved state, and nothing else of this process.
    let home = book.fixture.context.home.clone();
    let crashed = home.join("crashed");

    for folder in ["data", "state"] {
        if home.join(folder).exists() {
            copy(&home.join(folder), &crashed.join(folder));
        }
    }

    book.fixture.stop(worker).await;

    let _ = book.provider.stop().await;

    let mut recovered = state::Store::load(crashed.join("data/sessions/index.json")).unwrap();
    let task = recovered.tasks.get_mut(&book.fixture.id).unwrap();

    assert_eq!(task.status, TaskStatus::Queued);

    task.next = unix_seconds();
    recovered.save().unwrap();

    let next = Book::new(Reading { mode: "write", ..Reading::default() }, rounds(2)).await;

    book.fixture.context.sessions = Arc::new(Mutex::new(recovered));
    book.fixture.context.stop = Arc::new(Stop::new());
    book.fixture.context.plugins = next.fixture.context.plugins.clone();
    book.provider = Arc::clone(&next.provider);

    assert_eq!(book.run(TaskStatus::Completed).await, "The whole book is read.");
    assert_eq!(book.writes() + &next.writes(), "1.txt\n2.txt\n3.txt\n4.txt\n5.txt\n6.txt\n");
}

#[tokio::test]
async fn two_steps_without_anything_new_stop_the_task_and_say_why() {
    let book = Book::new(Reading { mode: "repeat", ..Reading::default() }, rounds(2)).await;
    let text = book.run(TaskStatus::Blocked).await;

    // The first step read a page, which was new.

    assert_eq!(book.steps(), 3);
    assert!(text.contains("2 steps in a row brought nothing new"), "{text}");
    assert!(text.contains("2 rounds with tools (`limits.steps`)"), "{text}");
    assert!(text.contains("It tried `file_read`."), "{text}");
}

#[tokio::test]
async fn the_allowance_of_a_task_also_covers_its_checkpoints() {
    let book = Book::new(Reading { usage: 5_000, ..Reading::default() }, |config| {
        config.limits.steps = 2;
        config.inference.task_tokens = Some(12_000);
    })
    .await;

    let text = book.run(TaskStatus::Blocked).await;

    assert!(text.contains("token allowance of 12000 (`inference.task_tokens`)"), "{text}");
    assert_eq!(book.endings(), 0);
}

#[tokio::test]
async fn a_task_that_never_saves_stops_even_when_it_finds_something_new_each_time() {
    let book = Book::new(Reading { mode: "wander", ..Reading::default() }, rounds(1)).await;
    let text = book.run(TaskStatus::Blocked).await;

    assert_eq!(book.steps(), u64::from(state::UNSAVED_LIMIT));
    assert!(text.contains("5 steps in a row ended without a checkpoint"), "{text}");
}

#[tokio::test]
async fn a_step_sends_large_results_once_and_can_read_them_again() {
    let reading = Reading { mode: "large", window: 400_000, ..Reading::default() };
    let book = Book::new(reading, rounds(10)).await;

    assert_eq!(book.run(TaskStatus::Completed).await, "The whole book is read.");
    assert_eq!((book.steps(), book.endings()), (1, 0));

    let requests = book.requests();
    let seen = |index: usize| requests[index]["seen"].as_str().unwrap();

    // The end of the first page goes out until two newer ones are there and it is worth it, and
    // comes back when the model asks for it.

    assert!(seen(0).contains("tokens, input and output of all its calls together"));
    assert!(seen(1).contains("; end of large-1.txt"));
    assert!(!seen(PAGES).contains("; end of large-1.txt"));
    assert!(seen(PAGES).contains(&format!("; end of large-{PAGES}.txt")));
    assert!(seen(PAGES + 1).contains("; end of large-1.txt"));
    assert!(seen(PAGES + 1).contains("Half of this step is used"));
}

/// Prints what tasks of several lengths send in all, for a comparison before and after a change
/// to `tasks/results.rs`. It is no check of its own.
#[tokio::test]
#[ignore = "measures and checks nothing"]
async fn measure_what_long_tasks_send() {
    for pages in [6, 12, 15] {
        let reading = Reading { mode: "large", window: 400_000, pages, ..Reading::default() };
        let book = Book::new(reading, rounds(32)).await;

        book.run(TaskStatus::Completed).await;

        let requests = book.requests();
        let sent = requests.iter().map(|request| request["seen"].as_str().unwrap().len());

        eprintln!(
            "measured {pages} pages: {} characters, {} calls, {} steps",
            sent.sum::<usize>(),
            requests.len(),
            book.steps(),
        );
    }
}
