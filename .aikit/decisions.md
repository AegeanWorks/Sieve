# Decisions

Why this project is built the way it is, oldest first. One entry per decision that changes a
contract, a dependency, a data format or the architecture; IDs are consecutive and never reused.

<!-- Entry format:
### ADR-NNN: <decision in one line>
- **Date**: YYYY-MM-DD
- **Status**: Accepted
- **Context**: <what forced the decision>
- **Decision**: <what was decided>
- **Consequences**: <what follows, including what it costs>
-->

### ADR-001: Pike VM instead of backtracking, and no backreferences
- **Date**: 2026-11-19
- **Status**: Accepted
- **Context**: The user asked for a genuinely new Rust project; Sieve is a regex engine in a domain AegeanWorks has never touched. A naive backtracking matcher would be simple but would allow catastrophic exponential blow-up, and backreferences/look-around require state that a bounded-state VM cannot provide.
- **Decision**: Compile patterns with Thompson construction into a small instruction program and execute it with a Pike VM that keeps threads in priority order, de-duplicates by program counter, and supports capture slots. Reject backreferences and look-around with a clear parse error. Keep the crate dependency-free.
- **Consequences**: Matching is linear in input size times program size and deterministic; --debug can print every instruction. The cost is that a small set of PCRE features is intentionally unavailable, and leftmost-first priority has to be encoded carefully in Split ordering and the VM's branch-path comparison (see ADR-002).

### ADR-002: Branch-path priority in the Pike VM
- **Date**: 2026-11-19
- **Status**: Accepted
- **Context**: Differential review against Python re found that a per-position numeric thread priority returned wrong spans: a later-starting match with priority 0 could override an earlier match, and an exit match's priority was reused at the next position so greedy loops never extended. 22 of 463 randomized cases disagreed.
- **Decision**: Attach to every VM thread the sequence of Split branches taken (0 preferred, 1 alternative). Order matches and runnable threads by (start position, branch path) lexicographically, and return a match only when no runnable thread has a better pair. Word boundaries now use the same ASCII definition as `\w`.
- **Consequences**: Greedy and lazy quantifiers, alternation priority and counted repeats now agree with a backtracking leftmost-first engine across all 783 fuzzed cases; paths cost a small Vec per thread. Eight permanent regression tests pin the previously failing cases.
