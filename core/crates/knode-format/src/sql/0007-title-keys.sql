-- Schema version 7: titles are compared in Unicode NFC, so an e with an accent is the same letter
-- however it was typed. SQL cannot do it: after this, the program makes nodes.title_key again from
-- the titles and, where a key or a path was not in NFC, reads again the links of every body.

-- What is no link that waits: [[ ]], and the name of a file of the node, written in a table.
DELETE FROM unresolved_links WHERE target_key = '' OR EXISTS (
    SELECT 1 FROM attachments a WHERE a.node_id = source_id AND a.name = target
);
