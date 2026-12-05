CREATE TABLE IF NOT EXISTS kotoyose.handoffs (
    conversation_key text NOT NULL,
    owner text NOT NULL,
    record jsonb NOT NULL,
    PRIMARY KEY (conversation_key, owner)
);
