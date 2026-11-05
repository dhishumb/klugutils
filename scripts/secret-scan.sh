#!/usr/bin/env bash
# Pattern scan of the whole git history for committed secrets.
#
#   scripts/secret-scan.sh            # every ref (git log -p --all)
#   scripts/secret-scan.sh <rev-range> # e.g. v6.15.0..HEAD
#   SECRET_SCAN_SUMMARY=1 scripts/secret-scan.sh   # counts by kind only
#
# Prints one line per hit: `<commit> <path> <kind>` - NEVER the matched
# value (a found secret must not be copied into a terminal scrollback, a
# CI log or a chat). Exit 0 when nothing is found, 1 on hits, 2 on error.
#
# gitleaks is not installed on the owner's machines, so this is the
# equivalent the security baseline asks for. Only added lines (`+`) are
# scanned: a secret in history was added by some commit.
#
# Kinds:
#   aws-key      AKIA / ASIA access key ids
#   private-key  -----BEGIN ... PRIVATE KEY-----
#   github       ghp_ / gho_ / ghu_ / ghs_ / ghr_ tokens, github_pat_
#   sk-key       sk-... API keys (OpenAI style)
#   slack        xoxb- / xoxp- / xoxa- / xoxs- tokens
#   jwt          eyJ...eyJ... (a header and a payload, base64url)
#   assign       password / secret / token = <literal of 8+ chars>: a
#                quoted literal in any file, or a bare value in a
#                config-shaped file (.env .toml .yaml .yml .json .ini
#                .cfg .conf .properties .sh). Template placeholders
#                ({{..}}, ${..}, <..>, ********, $VAR) are skipped.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

range=("--all")
if [ "$#" -gt 0 ]; then
    range=("$@")
fi

git log -p --no-color --no-ext-diff --format='commit %H' "${range[@]}" |
    SECRET_SCAN_SUMMARY="${SECRET_SCAN_SUMMARY:-}" perl -ne '
    BEGIN { $hits = 0; %kinds = (); %seen = (); }
    if (/^commit ([0-9a-f]{40})$/) { $commit = substr($1, 0, 12); next; }
    if (/^\+\+\+ (?:b\/)?(.*)$/) { $path = $1; next; }
    next unless /^\+/;
    my $l = substr($_, 1);
    my @k;
    push @k, "aws-key" if $l =~ /\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/;
    push @k, "private-key" if $l =~ /-----BEGIN (?:[A-Z]+ )*PRIVATE KEY-----/;
    push @k, "github" if $l =~ /\b(?:gh[pousr]_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9_]{22,})/;
    push @k, "sk-key" if $l =~ /(?<![A-Za-z0-9_-])sk-[A-Za-z0-9_-]{20,}/;
    push @k, "slack" if $l =~ /\bxox[bpas]-[A-Za-z0-9-]{10,}/;
    push @k, "jwt" if $l =~ /\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*/;
    my $cfg = $path =~ /(?:^|\/)\.env|\.(?:toml|ya?ml|json|ini|cfg|conf|properties|sh)$/i;
    while ($l =~ /(password|passwd|secret|token)["\x27]?\s*[:=]\s*(\S+)/gi) {
        my $v = $2;
        $v =~ s/[,;]+$//;
        my $quoted = $v =~ /^["\x27]([^"\x27\s]{8,})["\x27]/;
        my $inner = $quoted ? $1 : $v;
        next unless $quoted || ($cfg && length($v) >= 8 && $v !~ /^["\x27]/);
        next if $inner =~ /\{\{|\$\{|^<.*>$|^\*+$|^\$[A-Z_]/;
        push @k, "assign";
        last;
    }
    for my $kind (@k) {
        my $key = "$commit $path $kind";
        next if $seen{$key}++;
        $hits++;
        $kinds{$kind}++;
        print "$key\n" unless $ENV{SECRET_SCAN_SUMMARY};
    }
    END {
        print STDERR "secret-scan: $hits hit(s)";
        print STDERR join("", map { "  $_=$kinds{$_}" } sort keys %kinds);
        print STDERR "\n";
        exit($hits ? 1 : 0);
    }
'
