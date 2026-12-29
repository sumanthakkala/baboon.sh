# The machine Linux builds are made on: Ubuntu 22.04, so that what is built runs there and on
# everything newer. `scripts/linux.sh` builds and uses it.
FROM ubuntu:22.04
COPY linux-deps.sh /tmp/linux-deps.sh
RUN /tmp/linux-deps.sh && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal -c clippy,rustfmt
ENV PATH=/root/.cargo/bin:$PATH CARGO_HOME=/root/.cargo CARGO_TARGET_DIR=/target
# The tests commit in throwaway repositories, and ask who is committing.
RUN git config --global user.name Builder && git config --global user.email builder@example.com \
 && git config --global --add safe.directory '*'
# What is linked at once would not fit in a small machine's memory with full debug information.
RUN mkdir -p /root/.cargo && printf '%s\n' \
  "[target.'cfg(target_os = \"linux\")']" 'rustflags = ["-C", "link-arg=-fuse-ld=mold"]' \
  '[profile.dev]' 'debug = "line-tables-only"' > /root/.cargo/config.toml
