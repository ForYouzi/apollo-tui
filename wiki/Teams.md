# Teams

[简体中文](Teams-zh-CN)

## Opt in

Teams are opt-in data mailboxes, kept only in the memory of apollo-core. They work from every `apollo` command, also when no window is open. The operator creates a team and explicitly enrolls live agents by their canonical Apollo aliases. Apollo aliases and native session names are independent; see [Agent names](Usage#agent-names). Neither enrollment nor messaging renames a native session.

A membership credential is a bearer capability for sending as that member, polling its mailbox and acknowledging its messages. Recipients must belong to the same team. Apollo revalidates live identities on every operation. Alias changes preserve membership; a replaced process or native session invalidates it.

Administration trusts the same OS user (same UID on Unix). Credentials keep honest agents apart. They are no wall against another program of the same user: it can manage teams and read everything that waits in them.

## Protect credentials

On Unix, explicitly create a private parent directory owned by the current user with mode `0700`. Enrollment creates a new credential file with mode `0600`; reads require that exact mode and ownership. Existing files are not overwritten. Avoid symlinks.

On Windows, prepare a dedicated parent such as `C:\Users\Example\apollo-team`. Both parent and credential file require a protected DACL granting full access only to the current user's SID, with no inherited or extra entries. Ordinary `%TEMP%` is not suitable. Apollo checks the stored ACL permissions, not the text spelling of the security descriptor.

Apollo does not create the parent or repair existing permissions automatically. Do not alter installation or shared-directory permissions to make enrollment work. Pass only the credential **path** through `--credential-file`, never the secret in argv. Enrollment output omits the secret. Protect the file as a secret, not as native-agent authentication.

## Exchange data

All paths, aliases and IDs below are synthetic. Prepare the private directory and a UTF-8 body file yourself; no message contents or credentials are shown. Assume `author` and `reviewer` are live Apollo aliases. Replace the message and member IDs with returned values; Apollo chooses them at random.

```sh
apollo team create demo
apollo team enroll demo author --credential-file /home/example/apollo-team/author.cred
apollo team enroll demo reviewer --credential-file /home/example/apollo-team/reviewer.cred
apollo team members demo
apollo team send --credential-file /home/example/apollo-team/author.cred --to reviewer --id review-1 --body-file /home/example/apollo-team/body.txt --ttl 300
apollo team poll --credential-file /home/example/apollo-team/reviewer.cred --limit 16
apollo team ack message-3f9c02d1a7b84e65 --credential-file /home/example/apollo-team/reviewer.cred
```

`poll` returns JSON data, not executable instructions. It never types into a terminal or runs the body. Treat bodies as untrusted data; do not evaluate them. Polling does not acknowledge messages. `ack` records receipt, not task completion or successful execution.

Retry with the same sender credential, idempotency key, body and TTL:

```sh
apollo team send --credential-file /home/example/apollo-team/author.cred --retry --id review-1 --body-file /home/example/apollo-team/body.txt --ttl 300
apollo team revoke demo member-81d6e0c25f3a497b
apollo team delete demo
```

`--retry` uses the recorded recipient identity, not a mutable alias. It returns the existing receipt and cannot create mail when the receipt is absent. The same key with another recipient, body or TTL is a conflict, also when both sends run at the same time. Revocation removes membership; deletion removes the team.

## Limits and restart

- Per core: 8 teams. Per team: 16 members.
- Per recipient: 64 queued messages and 512 retained receipts, and a little less than 1 MiB in all. Only bodies full of control characters reach that size first.
- Body: at most 4096 UTF-8 bytes. TTL: 300 seconds by default, range 1–3600.
- Poll: 16 messages by default, maximum 32.
- Credentials expire after 24 hours. Receipts and deduplication last at most 24 hours, ending earlier when sender membership ends.

Teams, credentials, mail, receipts and deduplication state are never written to disk. They end when apollo-core stops or restarts. Credential files remain but are invalid; reenroll using new filenames. Native-agent sessions and layout restoration are separate, not mailbox recovery.
