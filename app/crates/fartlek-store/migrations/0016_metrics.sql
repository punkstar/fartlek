-- Where metrics are served (MET-1). There is no row while they are not.
CREATE TABLE metrics (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    -- An IP address and a port.
    listen TEXT NOT NULL
) STRICT;
