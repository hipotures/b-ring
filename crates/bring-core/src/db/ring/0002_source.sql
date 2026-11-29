-- Where a file came from, as the uploading device saw it: the Android app
-- that created it (a package name such as "com.twitter.android") or the
-- address it was downloaded from ("https://…"). NULL when unknown, and for
-- files added on the Ring desktop.
ALTER TABLE uploads ADD COLUMN source TEXT;
ALTER TABLE files ADD COLUMN source TEXT;
