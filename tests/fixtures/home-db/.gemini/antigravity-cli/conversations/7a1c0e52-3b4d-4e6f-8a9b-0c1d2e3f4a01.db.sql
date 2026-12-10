-- The parts of a conversation database (conversations/<id>.db) that sessift reads.
CREATE TABLE `trajectory_meta` (`trajectory_id` text,`cascade_id` text,`trajectory_type` integer,`source` integer,PRIMARY KEY (`trajectory_id`));
CREATE TABLE `steps` (`idx` integer,`step_type` integer NOT NULL DEFAULT 0,`status` integer NOT NULL DEFAULT 0,`has_subtrajectory` numeric NOT NULL DEFAULT false,`metadata` blob,`error_details` blob,`permissions` blob,`task_details` blob,`render_info` blob,`step_payload` blob,`step_format` integer NOT NULL DEFAULT 0,PRIMARY KEY (`idx`));
CREATE TABLE `trajectory_metadata_blob` (`id` text DEFAULT "main",`data` blob,PRIMARY KEY (`id`));
-- CortexTrajectoryMetadata: 1 {1: workspace URI}, 2 created_at, 3 initialization id, 6 root conversation, 7 workspace URI, 18 project.
INSERT INTO trajectory_metadata_blob VALUES ('main', X'0A270A2566696C653A2F2F2F55736572732F616C6963652F776F726B2F626C6F67253230706F7374731206088F8090CD061A09696E69742D30303031322437613163306535322D336234642D346536662D386139622D3063316432653366346130313A2566696C653A2F2F2F55736572732F616C6963652F776F726B2F626C6F67253230706F73747392011364656661756C742D636C692D70726F6A656374');
